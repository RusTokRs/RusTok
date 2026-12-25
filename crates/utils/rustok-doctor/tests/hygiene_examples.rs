#[path = "fixtures/json_selected_copy.rs"]
mod json_selected_copy;

#[path = "fixtures/json_clone_ownership.rs"]
mod json_clone_ownership;

use std::path::Path;

use serde_json::{Value, json};

#[test]
fn identifies_filter_map_that_converts_errors_to_none() {
    let source = r#"fn run() {
    let a = inputs.iter().filter_map(|v| parse(v).ok()).collect();
    let b = inputs.into_iter().filter_map(
        Result::ok,
    ).collect();
    let c = inputs.iter().filter_map(|v| v.as_str()).collect();
    let d = "items.filter_map(Result::ok)";
    // inputs.filter_map(Result::ok);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/reader.rs"), source);
    assert!(
        findings
            .iter()
            .filter(|f| f.pattern_id == "P-FILTER-DROPPED-ERROR")
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic)
    );
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-FILTER-DROPPED-ERROR")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [2, 3]);
}

#[test]
fn detects_direct_json_decode_defaults_without_flagging_handled_errors() {
    let source = r#"fn run() {
    let a = serde_json::from_value(data).unwrap_or_default();
    let b = serde_json::from_str::<Vec<String>>(
        input,
    )
    .unwrap_or_default();
    let c = serde_json::from_value(data).map_err(json_err)?;
    let d = optional.unwrap_or_default();
    let e = "serde_json::from_value(data).unwrap_or_default()";
    // serde_json::from_value(data).unwrap_or_default();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    assert!(
        findings
            .iter()
            .filter(|f| f.pattern_id == "P-JSON-DECODE-DEFAULT")
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic)
    );
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-JSON-DECODE-DEFAULT")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [2, 3]);
}

#[test]
fn discarded_ok_statements_are_owned_by_compiler_diagnostics() {
    let source = r#"
fn run() {
    doc.set_peer_id(peer).ok(); // report
    (text.delete(0, len).ok()); // report
    meta.delete(key)
        .ok(); // report at operation
    let option = operation().ok();
    if operation().ok().is_some() {}
    return operation().ok();
}
fn keep() -> Option<()> { operation().ok() }
async fn other() {
    encode(&mut buffer).ok(); // report
    refresh().await.ok(); // report
    let _ = operation().ok();
    transaction.commit().await.ok();
    outbox.publish(event).await.ok();
    std::fs::read(path).ok();
    let value = operation().ok().flatten();
}
#[cfg(test)]
fn fixture() { operation().ok(); }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/operation.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.rule_name == "Call Error Converted to Option and Discarded")
        .map(|finding| finding.line)
        .collect();
    assert!(actual.is_empty());
    for (rule, line) in [
        ("P-TXN-ROLLBACK-SWALLOW", 16),
        ("P-SILENT-EVENT-DISCARD", 17),
        ("P-RUST-IO-ERROR-DISCARDED", 18),
    ] {
        assert!(
            findings
                .iter()
                .any(|finding| finding.pattern_id == rule && finding.line == line)
        );
    }
}

#[test]
fn directory_filter_map_ok_reviews_entry_errors_not_open_failures() {
    let source = r#"
fn inventory(path: &Path) -> Result<(), Error> {
    let mut entries = std::fs::read_dir(path).map_err(convert)?
        .filter_map(Result::ok)
        .filter(|entry| admitted(entry));
    let first = entries.next();
    let direct = std::fs::read_dir(path)?.filter_map(std::result::Result::ok);
    let checked = std::fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
    let custom = custom::read_dir(path)?.filter_map(Result::ok);
    let generic = values.into_iter().filter_map(Result::ok);
    let closure = std::fs::read_dir(path)?.filter_map(|entry| entry.ok());
    Ok(())
}
#[cfg(test)]
fn fixture() { let entries = std::fs::read_dir(path)?.filter_map(Result::ok); }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/inventory.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.rule_name == "Directory Iteration Errors Filtered Out")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [3, 7]);
}

#[test]
fn identifies_transaction_error_to_option_without_duplicate_let_findings() {
    let source = "async fn run() {\n transaction.rollback().await.ok();\n tx\n  .commit()\n  .await\n  .ok();\n let _ = txn.rollback().await.ok();\n let _ =\n  transaction.rollback().await.ok();\n transaction.rollback().await?;\n // transaction.rollback().await.ok();\n}\n";
    let findings = rustok_doctor::scan_source(Path::new("src/runtime.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TXN-ROLLBACK-SWALLOW")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [2, 3, 7, 8]);
}

#[test]
fn conventional_test_support_files_do_not_report_test_only_panics() {
    let source = "fn fixture() { connection().expect(\"fixture\"); }\n";
    for path in [
        "src/test_support.rs",
        "src/structured_test_support.rs",
        "crates/utils/rustok-test-utils/src/db.rs",
    ] {
        assert!(
            rustok_doctor::scan_source(Path::new(path), source)
                .iter()
                .all(|finding| finding.pattern_id != "P-ZERO-PANIC-PROD")
        );
    }
    assert!(
        rustok_doctor::scan_source(Path::new("src/runtime_support.rs"), source)
            .iter()
            .any(|finding| finding.pattern_id == "P-ZERO-PANIC-PROD")
    );
}

#[test]
fn completed_constants_do_not_hide_panics_in_later_functions() {
    let source = r#"const LIMIT: usize = 2;
const SIZES: [u8;
    2] = [1, 2];
fn request(value: Option<u8>) -> u8 {
    value.unwrap()
}
static SAFE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("constant").expect("valid constant")
});
fn next(value: Option<u8>) -> u8 {
    value.expect("runtime input")
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/runtime.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ZERO-PANIC-PROD")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [5, 11]);
}

#[test]
fn propagated_errors_are_not_reported_as_discarded() {
    let source = r#"async fn execute(tx: Transaction) -> Result<(), Error> {
    let _ = self.get_brand(tenant_id, brand_id, None).await?;
    let _ = operation()
        .await?;
    let _ = tx.commit().await?;
    let _ = operation().await;
    let _ = tx.rollback().await;
    let _ = { guard()?; operation() };
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let discarded: Vec<_> = findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.pattern_id,
                "P-ANTI-SWALLOW" | "P-TXN-ROLLBACK-SWALLOW"
            )
        })
        .map(|finding| (finding.line, finding.pattern_id))
        .collect();
    assert_eq!(
        discarded,
        [
            (6, "P-ANTI-SWALLOW"),
            (7, "P-TXN-ROLLBACK-SWALLOW"),
            (8, "P-ANTI-SWALLOW")
        ]
    );
}

#[test]
fn reports_serialization_error_as_empty_collection_entry() {
    // Historical Fly schema mirrors (032dc7e9) and the current diff shape.
    let source = r#"fn build(contract: Contract, page: Page, component: Component) {
    object.insert("x-fly-fields".to_string(),
        serde_json::to_value(&contract.fields).unwrap_or(Value::Array(Vec::new())));
    object.insert("x-fly-computed".to_string(),
        serde_json::to_value(&contract.computed).unwrap_or(Value::Array(Vec::new())));
    pages.entry(key).or_default()
        .push((index, serde_json::to_value(page).unwrap_or(Value::Null)));
    components.entry(key).or_default()
        .push(serde_json::to_value(component).unwrap_or(serde_json::Value::Null));
    object.insert(key, serde_json::to_value(item).unwrap_or_default());
    object.insert(key, serde_json::to_value(kind).unwrap_or(Value::String("page".to_string())));
    object.insert(key, serde_json::to_value(item)?);
    object.insert(key, serde_json::to_value(item).unwrap_or_else(|error| { warn(error); Value::Null }));
    let presentation = serde_json::to_string(value).unwrap_or_default();
    object.insert(key, local::to_value(item).unwrap_or(Value::Null));
    object.insert(key, option.unwrap_or(Value::Null));
    object.insert(key, serde_json::to_value(item).unwrap_or(Value::Array(values)));
}"#;
    let findings = rustok_doctor::scan_source(Path::new("src/report.rs"), source);
    let mut lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ANTI-SWALLOW")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [3, 5, 7, 9, 10]);
}

#[test]
fn discard_review_distinguishes_propagated_tails_from_discarded_results() {
    let source = r#"fn read(input: &str) -> Result<u8, std::num::ParseIntError> {
    input.parse()
}
pub fn review(input: &str) -> Result<(), std::num::ParseIntError> {
    let _ = {
        read(input)?;
        read(input)?
    };
    let _ = { read(input)?; read(input) };
    let _ = read(input); let _ = { read(input)? };
    let _ = (
        read(input)?
    );
    let _ = (|| read(input))();
    let _ = 'value: { if input.is_empty() { break 'value read(input); } Ok(read(input)?) };
    Ok(())
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    for text in [
        source.to_owned(),
        format!("\u{feff}{}", source.replace('\n', "\r\n")),
    ] {
        let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), &text);
        let lines: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-ANTI-SWALLOW")
            .map(|finding| finding.line)
            .collect();
        assert_eq!(lines, [9, 10, 14, 15], "{findings:?}");
    }
}

#[test]
fn discard_review_requires_propagation_in_every_branch() {
    let source = r#"use std::num::ParseIntError;

fn read(text: &str) -> Result<u8, ParseIntError> {
    text.parse()
}

pub fn review(first: &str, second: &str, pick: bool) -> Result<(), ParseIntError> {
    let _ = if pick {
        read(first)?
    } else {
        read(second)?
    };
    let _ = match pick {
        true => read(first)?,
        false => read(second)?,
    };
    let _ = if pick { read(first) } else { Ok(read(second)?) };
    let _ = match pick {
        true => read(first),
        false => Ok(read(second)?),
    };
    let _ = match pick {
        true => if first.is_empty() { read(second)? } else { read(first)? },
        false => read(second)?,
    };
    Ok(())
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ANTI-SWALLOW")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [17, 18], "{findings:?}");
}

#[test]
fn discard_review_bounds_the_total_work_across_match_arms() {
    let arms = (0..80)
        .map(|index| format!("{index} => read()?,\n"))
        .collect::<String>();
    let source = format!(
        "fn review(choice: u8) -> Result<(), Error> {{\n    let _ = match choice {{\n{arms}_ => read()?,\n    }};\n    Ok(())\n}}"
    );
    syn::parse_file(&source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), &source);
    assert!(
        findings
            .iter()
            .any(|finding| { finding.pattern_id == "P-ANTI-SWALLOW" && finding.line == 2 })
    );
}

#[test]
fn reviews_column_filtered_triggers_in_migration_literals() {
    let source = r##"
// CREATE TRIGGER ignored AFTER UPDATE OF revision ON products;
async fn up() {
    execute(r#"
        CREATE TRIGGER product_revision
        AFTER UPDATE OF revision, tenant_id ON products
        FOR EACH ROW EXECUTE FUNCTION refresh();
        CREATE TRIGGER product_safe
        AFTER UPDATE ON products
        FOR EACH ROW EXECUTE FUNCTION refresh();
    "#).await;
}
#[cfg(test)]
mod tests {
    const TEST_SQL: &str = "CREATE TRIGGER t AFTER UPDATE OF v ON t;";
}
#[cfg(test)] mod test { const SQL: &str = "CREATE TRIGGER t AFTER UPDATE OF v ON t;"; }
"##;
    let findings =
        rustok_doctor::scan_source(Path::new("src/migrations/m20260101_trigger.rs"), source);
    let triggers: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-TRIGGER-ROW-CHANGE")
        .collect();
    assert_eq!(triggers.len(), 1);
    assert_eq!(triggers[0].line, 6);
    assert_eq!(triggers[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert!(
        rustok_doctor::scan_source(Path::new("src/service.rs"), source)
            .iter()
            .all(|finding| finding.pattern_id != "P-TRIGGER-ROW-CHANGE")
    );
}

#[test]
fn reports_historical_and_rollback_trigger_definitions_as_candidates() {
    let source = include_str!(
        "../../../modules/rustok-product/src/migrations/m20261109_000040_fix_index_graph_update_trigger.rs"
    );
    let findings =
        rustok_doctor::scan_source(Path::new("src/migrations/m20261109_000040.rs"), source);
    let triggers: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-TRIGGER-ROW-CHANGE")
        .collect();
    assert_eq!(triggers.len(), 1);
    assert_eq!(triggers[0].line, 48);
}

#[test]
fn reactive_boundaries_keep_all_discarded_reads_in_a_large_component() {
    let source = [
        "fn component() {\r\n",
        "    // create_effect(move |_| {\r\n",
        "    let _ = early_signal.get();\r\n",
        "    create_effect(move |_| {\r\n",
        "        let _view = view! { {\r\n",
        "            let _ = nested_signal.get();\r\n",
        "        } };\r\n",
        &"        consume(r#\"данные: } ] )\"#);\r\n".repeat(900),
        "        let _ = live_signal.get();\r\n",
        "    });\r\n",
        "    let _ = late_state.get();\r\n",
        "}\r\n",
    ]
    .concat();

    let locations: Vec<_> = rustok_doctor::scan_source(Path::new("src/component.rs"), &source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-LEPTOS-DEAD-SIGNAL")
        .map(|finding| (finding.line, finding.content))
        .collect();
    assert_eq!(
        locations,
        [
            (3, "let _ = early_signal.get();".to_owned()),
            (910, "let _ = late_state.get();".to_owned()),
        ]
    );
}

#[test]
fn preserves_established_hygiene_examples() {
    let examples: Vec<Value> =
        serde_json::from_str(include_str!("hygiene_examples.json")).expect("valid examples");
    let mut differences = Vec::new();
    for (index, example) in examples.iter().enumerate() {
        let path = Path::new(example["path"].as_str().expect("example path"));
        let source = example["source"].as_str().expect("example source");
        let findings = rustok_doctor::scan_source(path, source);
        let actual: Vec<Value> = findings
            .iter()
            .map(|finding| {
                json!({
                    "pattern_id": finding.pattern_id,
                    "rule_name": finding.rule_name,
                    "severity": finding.severity,
                    "confidence": finding.confidence,
                    "line": finding.line,
                    "content": finding.content,
                    "message": finding.message,
                    "suggested_fix": finding.suggested_fix,
                })
            })
            .collect();
        if json!(actual) != example["findings"] {
            differences.push(format!(
                "example {index} {}\nexpected: {}\nactual: {}",
                path.display(),
                example["findings"],
                json!(actual)
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n\n"));
}

#[test]
fn vendored_paths_only_suppress_unfinished_markers() {
    let findings = rustok_doctor::scan_source(
        Path::new("crates/libs/vendored-code/src/lib.rs"),
        "// TODO upstream\nfn run() { let _ = operation(); }\n",
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.pattern_id != "P-UNFINISHED-CODE")
    );
    // The vendored exemption affects only incomplete markers.
    let other = rustok_doctor::scan_source(
        Path::new("crates/libs/vendored-code/src/lib.rs"),
        "include!(\"local.rs\");\n",
    );
    assert!(
        other
            .iter()
            .any(|finding| finding.pattern_id == "P-ZERO-INCLUDE")
    );
}

#[test]
fn incomplete_markers_in_inline_tests_are_excluded() {
    let source = "#[cfg(test)]\nmod tests {\n  // TODO test fixture\n  #[test] fn t() { todo!(\"fixture\"); }\n}\n// TODO production\n";
    let findings = rustok_doctor::scan_source(Path::new("src/lib.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-UNFINISHED-CODE")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [6]);
}

#[test]
fn reports_metadata_preflight_without_stream_accumulation_bound() {
    // Reduced from SourceObjectStore::get_source_blob before 962c5c70.
    let before = r#"async fn read_blob(path: &Path) -> Result<Vec<u8>, Error> {
    let mut file = tokio::fs::File::open(path).await?;
    let metadata = file.metadata().await.map_err(io_error)?;
    if metadata.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; STREAM_CHUNK_BYTES];
    loop {
        let read = file.read(&mut buffer).await.map_err(io_error)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes.extend_from_slice(&buffer[..read]);
    }
    Ok(bytes)
}"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/source_object.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(before), [16]);
    let bounded = before.replace("    loop {", "    let mut total = 0u64;\n    loop {").replace("        hasher.update", "        total += read as u64;\n        if total > MAX_BYTES { return Err(Error::TooLarge); }\n        hasher.update");
    assert!(scan(&bounded).is_empty());
    let digest_only = before.replace("        bytes.extend_from_slice(&buffer[..read]);\n", "");
    assert!(scan(&digest_only).is_empty());
    let different_reader = before.replace("file.read(&mut buffer)", "other.read(&mut buffer)");
    assert!(scan(&different_reader).is_empty());
    let simple = before
        .replace("    let mut hasher = Sha256::new();\n", "")
        .replace("        hasher.update(&buffer[..read]);\n", "");
    assert_eq!(scan(&simple).len(), 1);
    let limited = simple.replace(
        "    let mut buffer",
        "    let mut file = file.take(MAX_BYTES);\n    let mut buffer",
    );
    assert!(scan(&limited).is_empty());
}

#[test]
fn reports_whole_object_store_reads_from_typed_storage_fields() {
    let source = r#"
use rustok_storage::{ObjectKey, StorageRuntime};
use object_store::{ObjectStoreExt, path::Path};
struct Owner<A> { storage: StorageRuntime, authorizer: A }
impl<A> Owner<A> {
    async fn copy(&self, key: &Path) -> Result<(), Error> {
        let bytes = self.storage.objects.get(key).await.map_err(convert)?.bytes().await.map_err(convert)?; // report
        verify_bytes(&bytes)?;
        Ok(())
    }
    async fn verify(&self, key: &Path) -> Result<(), Error> {
        let bytes = self.storage.objects.get(key).await?.bytes().await?; // report
        verify_bytes(&bytes)
    }
    async fn bounded(&self, key: &Path) -> Result<(), Error> {
        let result = self.storage.objects.get(key).await?;
        let mut stream = result.into_stream();
        while let Some(chunk) = stream.try_next().await? {
            if chunk.len() > LIMIT { return Err(Error::Large); }
        }
        Ok(())
    }
    async fn repeated(&self, keys: Vec<Path>) -> Result<(), Error> {
        for key in keys {
            let bytes = self.storage.objects.get(&key).await?.bytes().await?; // report
            verify_bytes(&bytes)?;
        }
        Ok(())
    }
    async fn nested_loop(&self, keys: Vec<Path>) -> Result<(), Error> {
        for batch in keys {
            for key in batch {
                let bytes = self.storage.objects.get(&key).await?.bytes().await?;
                verify_bytes(&bytes)?;
            }
        }
        Ok(())
    }
    async fn unrelated(&self, key: &Path, other: Other) -> Result<(), Error> {
        let bytes = other.storage.objects.get(key).await?.bytes().await?;
        verify_bytes(&bytes)
    }
    async fn ranged(&self, key: &Path) -> Result<(), Error> {
        let bytes = self.storage.objects.get_opts(key, bounded_options()).await?.bytes().await?;
        verify_bytes(&bytes)
    }
    async fn nested(&self, key: &Path) -> Result<(), Error> {
        let bytes = async { self.storage.objects.get(key).await?.bytes().await? }.await?;
        verify_bytes(&bytes)
    }
    #[cfg(test)]
    async fn fixture(&self, key: &Path) -> Result<(), Error> {
        let bytes = self.storage.objects.get(key).await?.bytes().await?;
        verify_bytes(&bytes)
    }
}
struct Lookalike { storage: custom::StorageRuntime }
impl Lookalike {
    async fn copy(&self, key: &Path) -> Result<(), Error> {
        let bytes = self.storage.objects.get(key).await?.bytes().await?;
        verify_bytes(&bytes)
    }
}
struct Generic<StorageRuntime> { storage: StorageRuntime }
impl<StorageRuntime> Generic<StorageRuntime> {
    async fn copy(&self, key: &Path) -> Result<(), Error> {
        let bytes = self.storage.objects.get(key).await?.bytes().await?;
        verify_bytes(&bytes)
    }
}
"#;
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/storage.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), expected);
    assert!(
        scan(&source.replace(
            "use rustok_storage::{ObjectKey, StorageRuntime};",
            "use custom::{ObjectKey, StorageRuntime};"
        ))
        .is_empty()
    );
    assert!(
        scan(&source.replace(
            "use object_store::{ObjectStoreExt, path::Path};",
            "use custom::ObjectStoreExt;"
        ))
        .is_empty()
    );
    assert!(
        scan(&source.replace("struct Owner<A>", "mod rustok_storage {}\nstruct Owner<A>"))
            .is_empty()
    );
}

#[test]
fn whole_object_upload_completion_reviews_chunk_before_late_size_check() {
    let path = "crates/modules/rustok-modules/src/data/upload.rs";
    let source = r#"use super::*;
use super::constants::*;
struct SeaOrmArtifactDataObjectUploadService<A> { storage: StorageRuntime, authorizer: A }
impl<A> SeaOrmArtifactDataObjectUploadService<A> {
    async fn complete(&self, rows: Vec<Row>) -> Result<(), Error> {
        for row in rows {
            let key = row.key;
            let size = row.size;
            let bytes = self.storage.objects.get(&key).await.map_err(error)?.bytes().await.map_err(error)?;
            if bytes.len() != size { return Err(Error::Integrity); }
        }
        Ok(())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .collect::<Vec<_>>()
    };
    let findings = selected(path, source);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 9);
    assert!(findings[0].rule_name.contains("Whole Object Store"));
    assert!(selected("src/upload.rs", source).is_empty());
    let oversized_import = format!(
        "use super::{{{}}};\n{source}",
        (0..300)
            .map(|n| format!("Symbol{n}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    assert!(selected(path, &oversized_import).is_empty());
    for clean in [
        source.replace("SeaOrmArtifactDataObjectUploadService", "OtherOwner"),
        source.replace("async fn complete", "async fn other"),
        source.replace("storage: StorageRuntime", "storage: custom::StorageRuntime"),
        source.replace("use super::*;", "use custom::*;"),
        format!("use custom::StorageRuntime;\n{source}"),
        format!("use custom::*;\n{source}"),
        format!("struct StorageRuntime;\n{source}"),
        source.replace("let bytes = self", "struct Local; let bytes = self"),
        source.replace(".get(&key)", ".get_opts(&key, bounded_options())"),
        source.replace(
            "let bytes = self.storage.objects.get(&key).await.map_err(error)?.bytes().await.map_err(error)?;",
            "let result = self.storage.objects.get(&key).await.map_err(error)?; let bytes = read_bounded(result, size).await?;",
        ),
        source.replace(
            "let bytes = self.storage.objects.get(&key).await.map_err(error)?.bytes().await.map_err(error)?;",
            "let bytes = async { self.storage.objects.get(&key).await.map_err(error)?.bytes().await.map_err(error)? }.await?;",
        ),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn reports_imported_filesystem_preflight_without_enforced_read_budget() {
    let source = r#"
use std::{fs::{self, OpenOptions}, io::Read};
fn tail(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > limit { return Err(Error::Invalid); }
    fs::read(path).map_err(error) // report here
}
fn stored(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if !metadata.is_file() || metadata.len() > limit { return Err(Error::Invalid); }
    let mut file = fs::File::open(path).map_err(error)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(error)?; // report here
    Ok(bytes)
}
fn cast(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if !metadata.is_file() { return Err(Error::Invalid); }
    if metadata.len() > MAX_BYTES as u64 { return Err(Error::Limit); }
    let bytes = fs::read(path).map_err(error)?; // report here
    Ok(bytes)
}
fn matched(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if missing(&error) => return Err(Error::Invalid),
        Err(error) => { return Err(convert(error)); }
    };
    if metadata.len() > MAX_BYTES { return Err(Error::Limit); }
    let bytes = fs::read(path).map_err(error)?; // report here
    Ok(bytes)
}
fn local_limit(path: &Path) -> Result<Vec<u8>, Error> {
    const LIMIT: u64 = 1024;
    let metadata = fs::metadata(path).map_err(error)?;
    if !metadata.is_file() { return Err(Error::Invalid); }
    if metadata.len() == 0 { return Err(Error::Invalid); }
    if metadata.len() > LIMIT { return Err(Error::Limit); }
    fs::read(path).map_err(error) // report here
}
fn bounded(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if metadata.len() > MAX_BYTES { return Err(Error::Limit); }
    let file = fs::File::open(path).map_err(error)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(error)?;
    Ok(bytes)
}
fn shadowed(path: &Path) -> Result<Vec<u8>, Error> {
    use custom::fs;
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if metadata.len() > MAX_BYTES { return Err(Error::Limit); }
    fs::read(path).map_err(error)
}
fn different(path: &Path, other: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if metadata.len() > MAX_BYTES { return Err(Error::Limit); }
    fs::read(other).map_err(error)
}
fn no_limit(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if !metadata.is_file() { return Err(Error::Invalid); }
    fs::read(path).map_err(error)
}
fn nonreturning_match(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = match fs::symlink_metadata(path) { Ok(m) => m, Err(_) => replacement() };
    if metadata.len() > MAX_BYTES { return Err(Error::Limit); }
    fs::read(path).map_err(error)
}
#[cfg(test)]
fn fixture(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if metadata.len() > MAX_BYTES { return Err(Error::Limit); }
    fs::read(path).map_err(error)
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/fs_preflight.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("// report here"))
        .map(|(index, _)| index + 1)
        .collect();
    assert_eq!(actual, expected);
    let unknown_import = source.replace(
        "use std::{fs::{self, OpenOptions}, io::Read};",
        "use custom::{fs::{self, OpenOptions}, io::Read};",
    );
    assert!(
        !rustok_doctor::scan_source(Path::new("src/custom_fs.rs"), &unknown_import)
            .iter()
            .any(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
    );
}

#[test]
fn reports_metadata_preflight_before_whole_file_read() {
    // Real module-build-worker isolation attestation, receipt and scenario.
    let source = r#"async fn receipt(path: PathBuf) -> Result<(), Error> {
    let metadata = tokio::fs::symlink_metadata(&path).await.map_err(error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file()
        || metadata.len() == 0 || metadata.len() > MAX_RECEIPT_BYTES {
        return Err(Error::Invalid);
    }
    let bytes = tokio::fs::read(&path).await.map_err(error)?;
    Ok(())
}
async fn scenario(path: PathBuf) -> Result<(), Error> {
    let metadata = tokio::fs::symlink_metadata(&path).await.map_err(error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() == 0 {
        return Err(Error::Invalid);
    }
    if metadata.len() > MAX_SCENARIO_BYTES { return Err(Error::Limit); }
    let bytes = tokio::fs::read(&path).await.map_err(error)?;
    Ok(())
}
fn attestation(path: &Path) -> Result<(), Error> {
    let metadata = std::fs::symlink_metadata(path).map_err(error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() { return Err(Error::Invalid); }
    if metadata.len() > MAX_ATTESTATION_BYTES { return Err(Error::Limit); }
    let mut file = std::fs::File::open(path).map_err(error)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).map_err(error)?;
    Ok(())
}
fn text(path: &Path) -> Result<(), Error> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() >= LIMIT { return Err(Error::Limit); }
    let text = std::fs::read_to_string(path)?;
    Ok(())
}"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/runner.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [7, 16, 25, 31]);

    // No inference through a different path, arbitrary guards or reordered
    // work. A take reader intentionally enforces its own bound.
    let bounded = source
        .replace(
            "tokio::fs::read(&path).await.map_err(error)?",
            "read_with_byte_limit(&path, LIMIT).await.map_err(error)?",
        )
        .replace(
            "&mut file, &mut bytes",
            "&mut file.take(LIMIT + 1), &mut bytes",
        )
        .replace(
            "std::fs::read_to_string(path)?",
            "read_text_with_limit(path, LIMIT)?",
        );
    assert!(scan(&bounded).is_empty());
    let different_path = source
        .replace("tokio::fs::read(&path)", "tokio::fs::read(&other)")
        .replace("std::fs::File::open(path)", "std::fs::File::open(other)")
        .replace(
            "std::fs::read_to_string(path)",
            "std::fs::read_to_string(other)",
        );
    assert!(scan(&different_path).is_empty());
    let unknown = source
        .replace(
            "let bytes = tokio::fs::read",
            "inspect(&path); let bytes = tokio::fs::read",
        )
        .replace(
            "let mut file = std::fs::File::open",
            "inspect(path); let mut file = std::fs::File::open",
        )
        .replace(
            "let text = std::fs::read_to_string",
            "inspect(path); let text = std::fs::read_to_string",
        );
    assert!(scan(&unknown).is_empty());
    let no_size_gate = source
        .replace("|| metadata.len() > MAX_RECEIPT_BYTES", "")
        .replace(
            "if metadata.len() > MAX_SCENARIO_BYTES { return Err(Error::Limit); }",
            "",
        )
        .replace(
            "if metadata.len() > MAX_ATTESTATION_BYTES { return Err(Error::Limit); }",
            "",
        )
        .replace(
            "if metadata.len() >= LIMIT { return Err(Error::Limit); }",
            "",
        );
    assert!(scan(&no_size_gate).is_empty());
    let opaque_condition = source
        .replace(
            "metadata.len() > MAX_RECEIPT_BYTES",
            "metadata.len() > MAX_RECEIPT_BYTES && owner_check()",
        )
        .replace(
            "metadata.len() > MAX_SCENARIO_BYTES",
            "metadata.len() > MAX_SCENARIO_BYTES && owner_check()",
        )
        .replace(
            "metadata.len() > MAX_ATTESTATION_BYTES",
            "metadata.len() > MAX_ATTESTATION_BYTES && owner_check()",
        )
        .replace(
            "metadata.len() >= LIMIT",
            "metadata.len() >= LIMIT && owner_check()",
        );
    assert!(scan(&opaque_condition).is_empty());
}

#[test]
fn growing_vec_dedup_reviews_real_order_preserving_membership_work() {
    // Real core dedup and Blog CSV tag parsing. Fixed literal inputs,
    // indexed membership and unrelated membership/output stay out.
    let source = r#"fn dedup<T: Eq + Clone>(input: Vec<T>) -> Vec<T> {
    let mut seen = Vec::new();
    let mut result = Vec::new();
    for item in input {
        if !seen.contains(&item) {
            seen.push(item.clone());
            result.push(item);
        }
    }
    result
}
fn parse_tags(raw: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for tag in parse_ui_csv(raw) {
        if !tags.contains(&tag) { tags.push(tag); }
    }
    tags
}
fn fixed() {
    let mut bases = Vec::new();
    for item in [1, 2, 3] { if !bases.contains(&item) { bases.push(item); } }
}
fn indexed(input: Vec<String>) {
    let mut seen = HashSet::new();
    for item in input { if !seen.contains(&item) { seen.insert(item); } }
}
fn unrelated(input: Vec<String>) {
    let mut seen = Vec::new();
    for item in input { if !seen.contains(&other) { seen.push(item); } }
}
fn unknown(input: Vec<String>) {
    let mut seen = Vec::new();
    for item in input { inspect(&item); if !seen.contains(&item) { seen.push(item); } }
}
fn bounded(input: Vec<String>) {
    let mut seen = Vec::new();
    for item in input { if seen.len() == 8 { break; } if !seen.contains(&item) { seen.push(item); } }
}
fn constant() {
    let mut seen = Vec::new();
    for item in FIXED { if !seen.contains(&item) { seen.push(item); } }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/util.rs"), source);
    let mut lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-SLICE-MEMBERSHIP-IN-LOOP")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            finding.line
        })
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [5, 15]);
}

#[test]
fn detects_queries_after_an_inner_loop() {
    let source = "async fn load() {\n for first in items {\n  for second in first.children {\n   inspect(second);\n  }\n  Entity::find().all(db).await;\n }\n}\n";
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    assert!(
        findings
            .iter()
            .any(|finding| finding.pattern_id == "P-BATCH-QUERY" && finding.line == 6)
    );
}

#[test]
fn detects_rustfmt_multiline_per_item_queries_without_flagging_batches() {
    // Workflow before 32a05230 and bounded SEO batch control 0e476cc2.
    let source = r#"async fn list(&self, executions: Vec<Execution>) {
    for exec in executions {
        let step_execs = WorkflowStepExecutionEntity::find()
            .filter(workflow_step_execution::Column::ExecutionId.eq(exec.id))
            .order_by(workflow_step_execution::Column::StartedAt, Order::Asc)
            .all(&self.db)
            .await?;
        result.push(execution_to_response(exec, step_execs));
    }
    for target_ids in target_ids.chunks(BULK_META_BATCH_SIZE) {
        let metas = seo_meta::Entity::find()
            .filter(seo_meta::Column::TargetId.is_in(target_ids.iter().copied()))
            .all(&self.db)
            .await?;
    }
    let step_rows = WorkflowStepExecutionEntity::find()
        .filter(workflow_step_execution::Column::ExecutionId.is_in(execution_ids))
        .all(&self.db)
        .await?;
    for exec in executions {
        let deferred = async move {
            WorkflowStepExecutionEntity::find()
                .filter(workflow_step_execution::Column::ExecutionId.eq(exec.id))
                .all(&db)
                .await
        };
        let other = unrelated().all(db)
            .await;
        Entity::find().all(db).await;
    }
    for translation in input.translations {
        let existing_translation = meta_translation::Entity::find()
            .filter(meta_translation::Column::MetaId.eq(meta.id))
            .filter(meta_translation::Column::Locale.eq(translation.locale.clone()))
            .one(txn)
            .await?;
        persist(existing_translation, translation, txn).await?;
    }
}"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let mut lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-BATCH-QUERY")
        .map(|f| f.line)
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [6, 29]);
    let migration = rustok_doctor::scan_source(Path::new("migration/src/m20260101.rs"), source);
    assert!(!migration.iter().any(|f| f.pattern_id == "P-BATCH-QUERY"));
}

#[test]
fn detects_multiline_include_without_flagging_generated_sources() {
    let source =
        "include!(\n  \"local.rs\"\n);\ninclude!(concat!(env!(\"OUT_DIR\"), \"generated.rs\"));\n";
    let findings = rustok_doctor::scan_source(Path::new("src/lib.rs"), source);
    let includes: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ZERO-INCLUDE")
        .collect();
    assert_eq!(includes.len(), 1);
    assert_eq!(includes[0].line, 1);
}

#[test]
fn identifies_unsupervised_task_spawns_without_flagging_supervised_or_tail_returns() {
    let source = r#"fn run() {
    // 1: comment spawn
    let text = "tokio::spawn(async move {});";
    // Standalone discarded spawn (line 4)
    tokio::spawn(async move {
        worker().await;
    });
    // Discarded with let _ = (line 8)
    let _ = tokio::spawn(async move {
        worker().await;
    });
    // Supervised: bound to a task handle
    let handle = tokio::spawn(async move {
        worker().await;
    });
    // Supervised: stored in a collection
    tasks.push(tokio::spawn(async move {
        worker().await;
    }));
    // Immediately awaited
    tokio::spawn(async move {
        worker().await;
    }).await.unwrap();
}

pub fn start_worker() -> JoinHandle<()> {
    tokio::spawn(async move {
        supervised_loop().await;
    })
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/worker.rs"), source);
    let orphans: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ORPHAN-SPAWN")
        .collect();

    assert_eq!(orphans.len(), 2);
    assert_eq!(orphans[0].line, 5);
    assert_eq!(orphans[1].line, 9);
    assert!(
        orphans
            .iter()
            .all(|f| f.severity == rustok_doctor::Severity::High)
    );

    // Ensure let _ = tokio::spawn did not trigger duplicate P-ANTI-SWALLOW
    assert!(
        findings
            .iter()
            .filter(|f| f.pattern_id == "P-ANTI-SWALLOW")
            .all(|f| f.line != 9)
    );
}

#[test]
fn identifies_unchecked_vec_set_len() {
    let source = r#"unsafe fn decompress() {
    let mut out = Vec::with_capacity(1024);
    out.set_len(512);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/ffi.rs"), source);
    let set_len_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-UNSAFE-VEC-SETLEN")
        .collect();

    assert_eq!(set_len_findings.len(), 1);
    assert_eq!(set_len_findings[0].line, 3);
    assert_eq!(
        set_len_findings[0].severity,
        rustok_doctor::Severity::Critical
    );
}

#[test]
fn identifies_client_per_request_allocation_in_async_or_loops() {
    let source = r#"
async fn send_probe() -> Result<()> {
    // 1: Client/socket per async call (lines 4, 5)
    let client = reqwest::Client::new();
    let udp = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
    Ok(())
}

fn process_items(items: Vec<String>) {
    for _ in items {
        // In loop allocation (line 12)
        let c = reqwest::Client::new();
    }
}

// Struct constructor (not in async, not in loop) - should NOT trigger
pub struct Service {
    client: reqwest::Client,
}
impl Service {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/adapter.rs"), source);
    let per_request: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-CLIENT-PER-REQUEST")
        .collect();

    assert_eq!(per_request.len(), 3);
    assert_eq!(per_request[0].line, 4);
    assert_eq!(per_request[1].line, 5);
    assert_eq!(per_request[2].line, 12);
}

#[test]
fn identifies_tls_danger_bypass() {
    let source = r#"
fn verify_sig() -> Result<HandshakeSignatureValid, rustls::Error> {
    Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
}

fn verify_cert() -> Result<ServerCertVerified, rustls::Error> {
    Ok(ServerCertVerified::assertion())
}

fn build_insecure_client() {
    let _ = reqwest::Client::builder().danger_accept_invalid_certs(true);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/tls.rs"), source);
    let bypasses: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TLS-DANGER-BYPASS")
        .collect();

    assert_eq!(bypasses.len(), 3);
    assert!(
        bypasses
            .iter()
            .all(|f| f.severity == rustok_doctor::Severity::Critical)
    );
}

#[test]
fn identifies_unbounded_network_buffer_allocation_and_respects_guards() {
    let source = r#"
fn insecure_read(buf: [u8; 4]) {
    let len = u32::from_be_bytes(buf) as usize;
    let mut response_bytes = vec![0u8; len];
}

fn secured_read_ensure(buf: [u8; 4], max: usize) -> Result<(), ()> {
    let len = u32::from_be_bytes(buf) as usize;
    ensure_frame_size(len, max)?;
    let mut response_bytes = vec![0u8; len];
    Ok(())
}

fn secured_read_max(buf: [u8; 4]) -> Result<(), ()> {
    let len = u32::from_be_bytes(buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(());
    }
    let mut response_bytes = vec![0u8; len];
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/protocol.rs"), source);
    let oom_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-UNBOUNDED-ALLOC-OOM")
        .collect();

    assert_eq!(oom_findings.len(), 1);
    assert_eq!(oom_findings[0].line, 3);
    assert_eq!(oom_findings[0].severity, rustok_doctor::Severity::Critical);
}

#[test]
fn detects_real_channel_admin_client_per_request() {
    let channel_file = include_str!("fixtures/channel_admin_rest_adapter.rs");
    let findings = rustok_doctor::scan_source(
        Path::new("crates/modules/rustok-channel/admin/src/transport/rest_adapter.rs"),
        channel_file,
    );
    let per_request: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-CLIENT-PER-REQUEST")
        .collect();

    // In get_json, post_json, put_json, delete_json
    assert_eq!(per_request.len(), 4);
    assert_eq!(per_request[0].line, 38);
    assert_eq!(per_request[1].line, 71);
    assert_eq!(per_request[2].line, 107);
    assert_eq!(per_request[3].line, 141);
}

#[test]
fn detects_non_production_comments_as_unfinished_code() {
    let source = r#"
fn quic_probe() {
    // Note: In production you'd use QUIC datagrams so this isn't production code
    run_raw_probe();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/probe.rs"), source);
    let unfinished: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-UNFINISHED-CODE")
        .collect();

    assert_eq!(unfinished.len(), 1);
    assert_eq!(unfinished[0].line, 3);
}

#[test]
fn identifies_blocking_io_in_async_code() {
    let source = r#"
async fn handle_request() -> Result<()> {
    let data = std::fs::read_to_string("config.toml")?;
    std::fs::write("log.txt", b"done")?;
    Ok(())
}

fn sync_handler() -> Result<()> {
    // Synchronous fn should NOT trigger P-BLOCKING-IO-IN-ASYNC
    let data = std::fs::read_to_string("config.toml")?;
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/handler.rs"), source);
    let blocking: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-BLOCKING-IO-IN-ASYNC")
        .collect();

    assert_eq!(blocking.len(), 2);
    assert_eq!(blocking[0].line, 3);
    assert_eq!(blocking[1].line, 4);
}

#[test]
fn identifies_overly_restrictive_pointer_arguments() {
    let source = r#"
pub fn bad_args(
    name: &String,
    items: &Vec<u32>,
    path: &PathBuf,
    opt: Option<&String>,
    opt_vec: Option<&Vec<String>>,
    slice_of_refs: &[&String],
) {
}

// In-place buffer mutation should NOT trigger
pub fn good_args(
    name: &str,
    items: &[u32],
    path: &Path,
    buf: &mut String,
    vec_buf: &mut Vec<u8>,
) {
}

// Trait conversion from &String should NOT trigger
pub fn from(value: &String) -> Self {
    Self
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/args.rs"), source);
    let ptr_args: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-PTR-ARG")
        .collect();

    assert_eq!(ptr_args.len(), 6);
    assert_eq!(ptr_args[0].line, 3);
    assert_eq!(ptr_args[1].line, 4);
    assert_eq!(ptr_args[2].line, 5);
    assert_eq!(ptr_args[3].line, 6);
    assert_eq!(ptr_args[4].line, 7);
    assert_eq!(ptr_args[5].line, 8);
}

#[test]
fn identifies_bare_allow_dead_code() {
    let source = r#"
#[allow(dead_code)]
fn unused_helper() {
}

#[expect(dead_code, reason = "temporary API stub")]
fn expected_stub() {
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/helper.rs"), source);
    let allow_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-STALE-ALLOW-LINT")
        .collect();

    assert_eq!(allow_findings.len(), 1);
    assert_eq!(allow_findings[0].line, 2);
}

#[test]
fn detects_pointer_argument_in_fulfillment_fixture() {
    let fulfillment_source = include_str!("fixtures/fulfillment_admin_core.rs");
    let findings = rustok_doctor::scan_source(
        Path::new("crates/modules/rustok-fulfillment/admin/src/core.rs"),
        fulfillment_source,
    );
    let ptr_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-PTR-ARG")
        .collect();
    assert_eq!(ptr_findings.len(), 1);
    assert_eq!(ptr_findings[0].line, 237);
}

#[test]
fn identifies_bare_allow_unused_imports_and_mut() {
    let source = r#"
#[allow(unused_imports)]
use std::time::Duration;

#[allow(unused_mut)]
fn test_mut() {
    let mut x = 1;
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let allow_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-STALE-ALLOW-LINT")
        .collect();

    assert_eq!(allow_findings.len(), 2);
    assert_eq!(allow_findings[0].line, 2);
    assert_eq!(allow_findings[1].line, 5);
}

#[test]
fn identifies_crate_and_bare_allow_deprecated() {
    let prod_source = concat!(
        "\n",
        "#",
        "![allow(deprecated)]\n\n",
        "#",
        "[allow(deprecated)]\n",
        "fn legacy_caller() {}\n\n",
        "#",
        "[expect(deprecated, reason = \"transitional compatibility bridge\")]\n",
        "fn tracked_caller() {}\n",
    );
    let prod_findings: Vec<_> =
        rustok_doctor::scan_source(Path::new("src/service.rs"), prod_source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-STALE-ALLOW-LINT")
            .collect();
    assert_eq!(prod_findings.len(), 2);
    assert_eq!(prod_findings[0].line, 2);
    assert_eq!(prod_findings[1].line, 4);

    let test_source = concat!(
        "\n",
        "#",
        "![allow(deprecated)]\n\n",
        "#",
        "[allow(deprecated)]\n",
        "#[test]\n",
        "fn exercises_transitional_shim() {}\n",
    );
    let test_findings: Vec<_> =
        rustok_doctor::scan_source(Path::new("tests/brand.rs"), test_source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-STALE-ALLOW-LINT")
            .collect();
    assert_eq!(test_findings.len(), 2);
    assert_eq!(test_findings[0].line, 2);
    assert_eq!(test_findings[1].line, 4);
}

#[test]
fn respects_invariant_comments_for_expect_calls() {
    let source = r#"
fn run() {
    // INVARIANT: statically guaranteed valid constant
    let a = parse("fixed").expect("valid");

    // Without invariant comment, this must be flagged
    let b = parse("dynamic").expect("might fail");
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let panic_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-ZERO-PANIC-PROD")
        .collect();

    assert_eq!(panic_findings.len(), 1);
    assert_eq!(panic_findings[0].line, 7);
}

#[test]
fn identifies_post_hoc_in_memory_tenant_checks() {
    let source = r#"
async fn validate_access(app: &App, tenant_id: Uuid) -> Result<()> {
    if app.tenant_id != tenant_id {
        return Err(Error::Forbidden);
    }
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let tenant_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TENANT-FALLBACK-LEAK")
        .collect();

    assert_eq!(tenant_findings.len(), 1);
    assert_eq!(tenant_findings[0].line, 3);
}

#[test]
fn tenant_transport_input_guard_is_not_a_post_hoc_row_check() {
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/service.rs"), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-TENANT-FALLBACK-LEAK")
            .collect::<Vec<_>>()
    };
    let qualified = r#"#[cfg(feature = "ssr")]
fn authorize(auth: &rustok_api::AuthContext, tenant_id: uuid::Uuid) -> Result<()> {
    if tenant_id.is_nil() { return Err(Error::Forbidden); }
    if auth.tenant_id != tenant_id { return Err(Error::Forbidden); }
    delegate(auth, tenant_id)
}
"#;
    assert!(selected(qualified).is_empty());
    assert!(selected(&format!("use leptos::prelude::*;\n{qualified}")).is_empty());
    let imported = r#"use rustok_api::{Action, RequestContext};
use uuid::Uuid;
impl Owner {
    async fn bind(&self, request: &RequestContext, tenant_id: Uuid) -> Result<()> {
        if request.tenant_id != tenant_id { return Err(Error::Forbidden); }
        let row = Entity::find_by_id(id).one(db).await?;
        if row.tenant_id != tenant_id { return Err(Error::Forbidden); }
        Ok(())
    }
}
"#;
    let findings = selected(imported);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 7);
    for source in [
        qualified.replace("rustok_api::AuthContext", "other::AuthContext"),
        qualified.replace("&rustok_api::AuthContext", "&mut rustok_api::AuthContext"),
        qualified.replace("uuid::Uuid", "TenantKey"),
        qualified.replace("if auth.tenant_id", "let auth = load(); if auth.tenant_id"),
        qualified.replace("if auth.tenant_id", "side_effect(); if auth.tenant_id"),
        qualified.replace(
            "return Err(Error::Forbidden); }\n    delegate",
            "return Ok(()); }\n    delegate",
        ),
        format!("mod rustok_api {{}}\n{qualified}"),
        format!("use other as rustok_api;\n{qualified}"),
        format!("use other::*;\n{qualified}"),
        qualified
            .replace("#[cfg(feature =", "#[cfg_attr(feature =")
            .replace("ssr\")]", "ssr\", other)]"),
    ] {
        assert_eq!(selected(&source).len(), 1, "{source}");
    }
    for source in [
        imported.replace(
            "use rustok_api::{Action, RequestContext};",
            "use other::RequestContext;",
        ),
        imported.replace("use uuid::Uuid;", "#[cfg(feature = \"x\")] use uuid::Uuid;"),
        format!("mod rustok_api {{}}\n{imported}"),
    ] {
        assert_eq!(selected(&source).len(), 2, "{source}");
    }
    let compound = qualified.replace(
        "if auth.tenant_id != tenant_id",
        "if auth.tenant_id != tenant_id || row.tenant_id != tenant_id",
    );
    assert_eq!(selected(&compound).len(), 1);
    let same_line = qualified.replace(
        "if auth.tenant_id != tenant_id { return Err(Error::Forbidden); }",
        "if auth.tenant_id != tenant_id { return Err(Error::Forbidden); } if row.tenant_id != tenant_id { return Err(Error::Forbidden); }",
    );
    assert_eq!(selected(&same_line).len(), 1);
    let fallback = qualified.replace(
        "if auth.tenant_id != tenant_id { return Err(Error::Forbidden); }",
        "if auth.tenant_id != tenant_id { return Err(Error::Forbidden); } let tenant_id = request.tenant_id.unwrap_or_default();",
    );
    let findings = selected(&fallback);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].rule_name, "Tenant Fallback Leakage");
}

#[test]
fn identifies_direct_print_in_production_code() {
    let source = r#"
pub fn calculate() -> u32 {
    println!("debugging calculation");
    eprintln!("error calculation");
    dbg!(42);
    println! { "block delimiter" }
    eprintln!["bracket delimiter"];
    42
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let print_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-LOG-RAW-PRINT")
        .collect();

    let lines: Vec<_> = print_findings.iter().map(|finding| finding.line).collect();
    assert_eq!(lines, [3, 4, 5, 6, 7]);
}

#[test]
fn detects_multiple_rust_includes_in_one_inherent_impl() {
    let source = r#"
mod ordinary { include!("complete_impl.rs"); }
impl Owner {
    include!("read.rs");
    include!("write.rs",);
}
impl Single { include!("only.rs"); }
impl Trait for Owner {
    include!("trait_read.rs");
    include!("trait_write.rs");
}
#[cfg(test)]
mod tests {
    impl Fixture {
        include!("fixture_read.rs");
        include!("fixture_write.rs");
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let split_impls: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-SPLIT-INHERENT-IMPL-HACK")
        .map(|finding| (finding.line, finding.evidence.clone()))
        .collect();
    assert_eq!(split_impls, [(4, rustok_doctor::Evidence::Ast)]);
}

#[test]
fn allows_direct_print_in_cli_and_tests() {
    let source = r#"
fn main() {
    println!("CLI output");
    eprintln!("CLI error");
}
"#;
    let cli_findings = rustok_doctor::scan_source(Path::new("src/bin/tool.rs"), source);
    assert!(
        cli_findings
            .iter()
            .all(|f| f.pattern_id != "P-LOG-RAW-PRINT")
    );

    let test_findings = rustok_doctor::scan_source(Path::new("tests/integration_test.rs"), source);
    assert!(
        test_findings
            .iter()
            .all(|f| f.pattern_id != "P-LOG-RAW-PRINT")
    );
}

#[test]
fn identifies_bare_allow_in_tuple_struct_field() {
    let source = r#"
struct ActiveJobHandle(#[allow(dead_code)] Uuid);
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let allow_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-STALE-ALLOW-LINT")
        .collect();

    assert_eq!(allow_findings.len(), 1);
    assert_eq!(allow_findings[0].line, 2);
}

#[test]
fn identifies_unreachable_in_production_code() {
    let source = r#"
pub fn map_status(val: &str) -> &'static str {
    match val {
        "active" => "active",
        _ => unreachable!(),
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let panic_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-ZERO-PANIC-PROD")
        .collect();

    assert_eq!(panic_findings.len(), 1);
    assert_eq!(panic_findings[0].line, 5);
}

#[test]
fn allows_unreachable_with_invariant_comment() {
    let source = r#"
pub fn map_status(val: &str) -> &'static str {
    match val {
        "active" => "active",
        // INVARIANT: validated by caller schema
        _ => unreachable!(),
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    assert!(findings.iter().all(|f| f.pattern_id != "P-ZERO-PANIC-PROD"));
}

#[test]
fn identifies_bare_string_error_in_result() {
    let source = r#"
pub fn parse_input(raw: &str) -> Result<Parsed, String> {
    Ok(Parsed)
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let error_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TYPED-DOMAIN-ERROR")
        .collect();

    assert_eq!(error_findings.len(), 1);
    assert_eq!(error_findings[0].line, 2);
    assert!(error_findings[0].message.contains("String"));
}

#[test]
fn identifies_bare_str_slice_error_in_result() {
    let source = r#"
pub fn check_status(raw: &str) -> Result<(), &'static str> {
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let error_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TYPED-DOMAIN-ERROR")
        .collect();

    assert_eq!(error_findings.len(), 1);
    assert_eq!(error_findings[0].line, 2);
}

#[test]
fn identifies_anyhow_in_domain_service() {
    let source = r#"
pub fn run_operation() -> Result<(), DomainError> {
    let _ = anyhow::bail!("failed");
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let error_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TYPED-DOMAIN-ERROR")
        .collect();

    assert_eq!(error_findings.len(), 1);
    assert_eq!(error_findings[0].line, 3);
}

#[test]
fn allows_strongly_typed_domain_errors_in_result() {
    let source = r#"
pub fn parse_settings() -> Result<std::collections::BTreeMap<String, String>, DomainError> {
    Ok(Default::default())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    assert!(
        findings
            .iter()
            .all(|f| f.pattern_id != "P-TYPED-DOMAIN-ERROR")
    );
}

#[test]
fn identifies_check_then_unwrap_pattern() {
    let source = r#"
pub fn extract_value(opt: Option<String>) -> String {
    if opt.is_some() {
        opt.unwrap()
    } else {
        "default".to_string()
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let check_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-CHECK-THEN-UNWRAP")
        .collect();

    assert_eq!(check_findings.len(), 1);
    assert_eq!(check_findings[0].line, 3);
    assert!(check_findings[0].message.contains("opt"));
}

#[test]
fn identifies_check_then_expect_pattern() {
    let source = r#"
pub fn extract_result(res: Result<String, DomainError>) -> String {
    if res.is_ok() {
        res.expect("validated")
    } else {
        "fallback".to_string()
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let check_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-CHECK-THEN-UNWRAP")
        .collect();

    assert_eq!(check_findings.len(), 1);
    assert_eq!(check_findings[0].line, 3);
}

#[test]
fn allows_idiomatic_pattern_matching() {
    let source = r#"
pub fn extract_value(opt: Option<String>) -> String {
    if let Some(val) = opt {
        val
    } else {
        "default".to_string()
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    assert!(
        findings
            .iter()
            .all(|f| f.pattern_id != "P-CHECK-THEN-UNWRAP")
    );
}

#[test]
fn identifies_sync_process_command_in_async_fn() {
    let source = r#"
pub async fn execute_task() -> Result<(), DomainError> {
    let status = std::process::Command::new("ls").status()?;
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let blocking_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-BLOCKING-IO-IN-ASYNC")
        .collect();

    assert_eq!(blocking_findings.len(), 1);
    assert_eq!(blocking_findings[0].line, 3);
}

#[test]
fn parses_dev_only_crates_from_cargo_manifest() {
    let manifest = r#"
[package]
name = "example-crate"

[dependencies]
tokio = { workspace = true }
sqlx-core = { package = "sqlx-custom", version = "0.8" }

[dev-dependencies]
tokio = { workspace = true, features = ["test-util"] }
serde_json = "1"
wiremock = "0.6"
my-helper = { package = "rustok-test-kit", path = "../kit" }
features-helper = { features = [
    "testing",
], version = "1" }

[target.'cfg(windows)'.dev-dependencies.'target-helper']
package = "rustok-target-kit"
version = "1"

[target.'cfg(windows)'.dependencies]
serde_json = "1"
"#;
    let dev_only = rustok_doctor::parse_dev_only_crates(manifest).expect("valid manifest");
    assert!(!dev_only.contains("tokio"));
    assert!(!dev_only.contains("sqlx_custom"));
    assert!(!dev_only.contains("serde_json"));
    assert!(dev_only.contains("wiremock"));
    assert!(dev_only.contains("my_helper"));
    assert!(!dev_only.contains("rustok_test_kit"));
    assert!(dev_only.contains("target_helper"));
    assert!(dev_only.contains("features_helper"));
    assert!(rustok_doctor::parse_dev_only_crates("[dev-dependencies").is_err());
}

#[test]
fn identifies_dev_dependency_leak_and_allows_cfg_test_usage() {
    let dev_only = rustok_doctor::parse_dev_only_crates(
        r#"
[dependencies]
tokio = "1"

[dev-dependencies]
tokio = "1"
wiremock = "0.6"
"#,
    )
    .expect("valid manifest");
    let source = r#"
use tokio::runtime::Runtime;
use wiremock::MockServer;

#[cfg(test)]
use wiremock::Mock;
use wiremock::Nearby;
#[cfg(not(test))]
use wiremock::Production;
#[cfg(all(
    test, feature = "optional"
))]
use wiremock::TestOnly;
#[cfg(any(test, feature = "optional"))]
use wiremock::CanRunInProduction;

#[cfg(test)]
mod tests {
    use wiremock::ResponseTemplate;
}
"#;
    let findings = rustok_doctor::scan_crate_source(Path::new("src/service.rs"), source, &dev_only);
    let leak_findings: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-DEV-DEP-PROD-LEAK")
        .collect();

    assert_eq!(
        leak_findings.iter().map(|f| f.line).collect::<Vec<_>>(),
        [3, 7, 9, 15]
    );
}

#[test]
fn dev_dependency_review_distinguishes_roots_from_nested_path_segments() {
    let source = r#"
use crate::wiremock::Local;
use self::wiremock::Local as Other;
use super::wiremock::Local as Parent;
use project::wiremock::Local as External;
use mód::r#wiremock::Local as Raw;
use ::wiremock::Mock;
use r#wiremock::MockServer;
use wiremock as fixtures;
extern crate wiremock as legacy_fixtures;
type Sample = project::Wrapper<wiremock::Mock>;
fn mixed() { crate::wiremock::local(); wiremock::remote(); }
#[cfg(all(test, feature = "extra"))]
use wiremock::TestOnly;
#[cfg(any(test, feature = "extra"))]
use wiremock::Feature;
"#;
    let dev_only =
        rustok_doctor::parse_dev_only_crates("[dev-dependencies]\nwiremock = '0.6'").unwrap();
    let findings = rustok_doctor::scan_crate_source(Path::new("src/lib.rs"), source, &dev_only);
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-DEV-DEP-PROD-LEAK")
            .map(|finding| finding.line)
            .collect::<Vec<_>>(),
        [7, 8, 9, 10, 11, 12, 16],
        "{findings:?}"
    );
}

#[test]
fn dev_dependency_review_preserves_roots_of_grouped_and_multiline_imports() {
    let source = "\u{feff}#!/usr/bin/env rustx\r\n";
    let source = format!(
        "{source}{}",
        r#"
use crate::{helper::Local, other::One};
use crate::modules::
    helper::Nested;
use {
    crate::modules::helper::{One, Two},
    other::{helper::Three, Four},
    {r#helper as real},
    helper::Remote,
};
use
    helper::Multiline;
#[cfg(all(test, feature = "extra"))]
use {
    helper::TestOnly,
};
#[cfg(any(test, feature = "extra"))]
use helper::Feature;
fn mixed() { use crate::{helper::Local}; mód::ok(); helper::remote(); }
"#
        .replace('\n', "\r\n")
    );
    let dev_only =
        rustok_doctor::parse_dev_only_crates("[dev-dependencies]\nhelper = '1'").unwrap();
    let findings = rustok_doctor::scan_crate_source(Path::new("src/lib.rs"), &source, &dev_only);
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-DEV-DEP-PROD-LEAK")
            .map(|finding| finding.line)
            .collect::<Vec<_>>(),
        [9, 10, 13, 19, 20],
        "{findings:?}"
    );
}

#[test]
fn honors_file_level_test_cfg_in_lexical_and_ast_checks() {
    let source = r#"#![cfg(all(test, feature = "simulation"))]
use my_helper::Fixture;
unsafe impl Send for Example {}
"#;
    let dev_only = rustok_doctor::parse_dev_only_crates(
        "[dev-dependencies]\nmy-helper = { package = 'rustok-test-kit', version = '1' }",
    )
    .expect("valid manifest");
    let findings =
        rustok_doctor::scan_crate_source(Path::new("src/simulation.rs"), source, &dev_only);
    assert!(findings.is_empty(), "{findings:?}");
    let production = rustok_doctor::scan_crate_source(
        Path::new("src/lib.rs"),
        "use my_helper::Fixture;\nuse rustok_test_kit::Another;",
        &dev_only,
    );
    assert_eq!(production.len(), 1);
    assert_eq!(production[0].pattern_id, "P-DEV-DEP-PROD-LEAK");
    assert_eq!(production[0].line, 1);
}

#[test]
fn identifies_grpc_deadline_exceeded_without_cancelled() {
    let bad = r#"
pub fn map_status(code: tonic::Code) -> PortErrorKind {
    match code {
        tonic::Code::DeadlineExceeded => PortErrorKind::Timeout,
        _ => PortErrorKind::Unavailable,
    }
}
"#;
    let good = r#"
pub fn map_status(code: tonic::Code) -> PortErrorKind {
    match code {
        tonic::Code::Cancelled | tonic::Code::DeadlineExceeded => PortErrorKind::Timeout,
        _ => PortErrorKind::Unavailable,
    }
}
"#;
    let bad_findings: Vec<_> = rustok_doctor::scan_source(Path::new("src/grpc/client.rs"), bad)
        .into_iter()
        .filter(|f| f.pattern_id == "P-GRPC-DEADLINE-STATUS")
        .collect();
    let good_findings: Vec<_> = rustok_doctor::scan_source(Path::new("src/grpc/client.rs"), good)
        .into_iter()
        .filter(|f| f.pattern_id == "P-GRPC-DEADLINE-STATUS")
        .collect();

    assert_eq!(bad_findings.len(), 1);
    assert_eq!(bad_findings[0].line, 4);
    assert!(good_findings.is_empty());
}

#[test]
fn identifies_raw_owner_fields_alongside_bounded_facts() {
    let bad = r#"
pub fn log_boundary(token_present: bool, error: &str) {
    tracing::warn!(
        token_present,
        ?error,
        "boundary rejected request"
    );
}
"#;
    let good = r#"
pub fn log_boundary(token_present: bool, error_kind: &str) {
    tracing::warn!(token_present, %error_kind, "boundary rejected request");
}
"#;
    let bad_findings: Vec<_> = rustok_doctor::scan_source(Path::new("src/adapter.rs"), bad)
        .into_iter()
        .filter(|f| f.pattern_id == "P-BOUNDED-OWNER-FACTS")
        .collect();
    let good_findings: Vec<_> = rustok_doctor::scan_source(Path::new("src/adapter.rs"), good)
        .into_iter()
        .filter(|f| f.pattern_id == "P-BOUNDED-OWNER-FACTS")
        .collect();

    assert_eq!(bad_findings.len(), 1);
    assert_eq!(bad_findings[0].line, 3);
    assert!(good_findings.is_empty());
}

#[test]
fn identifies_debug_assertions_outside_canonical_settings_owner() {
    let source = r#"
pub fn strict_headers_enabled() -> bool {
    !cfg!(debug_assertions)
}
"#;
    let non_owner: Vec<_> = rustok_doctor::scan_source(Path::new("src/security.rs"), source)
        .into_iter()
        .filter(|f| f.pattern_id == "P-RELEASE-SECURITY-MODE-DRIFT")
        .collect();
    let owner: Vec<_> =
        rustok_doctor::scan_source(Path::new("apps/server/src/common/settings.rs"), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RELEASE-SECURITY-MODE-DRIFT")
            .collect();

    assert_eq!(non_owner.len(), 1);
    assert_eq!(non_owner[0].line, 3);
    assert!(owner.is_empty());
}

#[test]
fn identifies_slop_comments_while_allowing_rationale_and_docs() {
    let source = r#"
/// Create a new account record.
pub fn create_account() {
    // Create a new buffer for downstream parsing.
    let _buf = Vec::<u8>::new();
    // INVARIANT: empty vector triggers fallback parser in legacy mode.
    let _flag = true;
}
"#;
    let slop_findings: Vec<_> = rustok_doctor::scan_source(Path::new("src/service.rs"), source)
        .into_iter()
        .filter(|f| f.pattern_id == "P-SLOP-COMMENT")
        .collect();

    assert_eq!(slop_findings.len(), 1);
    assert_eq!(slop_findings[0].line, 4);
    assert!(slop_findings[0].content.contains("Create a new buffer"));
}

#[test]
fn ast_select_rule_only_checks_cancelled_branch_futures() {
    let source = r#"
async fn run(writer: &mut Writer, rx: &mut Receiver<()>, enabled: bool) {
    tokio::select! {
        _ = writer.write_all(b"payload"), if enabled => {},
        _ = rx.recv() => {
            writer.write_all(b"handler").await;
        },
    }
}

async fn safe_io(
    reader: &mut Reader,
    writer: &mut Writer,
    read_buffer: &mut [u8],
    write_buffer: &[u8],
) {
    tokio::select! {
        _ = reader.read(read_buffer) => {},
        _ = writer.write(write_buffer) => {},
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/worker.rs"), source);
    let cancellation: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-SELECT-CANCEL-UNSAFE")
        .collect();

    assert_eq!(cancellation.len(), 1);
    assert_eq!(cancellation[0].line, 3);
    assert_eq!(cancellation[0].evidence, rustok_doctor::Evidence::Ast);
    assert!(cancellation[0].message.contains("write_all"));
}

#[test]
fn ast_unsafe_send_sync_rule_skips_test_only_impls() {
    let source = r#"
unsafe impl Send for RawHandle {}
unsafe impl Sync for RawHandle {}

#[cfg(test)]
mod tests {
    unsafe impl Send for TestHandle {}
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/handle.rs"), source);
    let unsafe_impls: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNSAFE-SEND-SYNC-CONTRACT")
        .collect();

    assert_eq!(unsafe_impls.len(), 2);
    assert_eq!(unsafe_impls[0].line, 2);
    assert_eq!(unsafe_impls[1].line, 3);
    assert!(
        unsafe_impls
            .iter()
            .all(|finding| finding.confidence == rustok_doctor::Confidence::Heuristic)
    );
}

#[test]
fn ast_ffi_rule_only_flags_panic_risks_at_non_unwinding_boundaries() {
    let source = r#"
extern "C" fn callback() {
    maybe().unwrap();
}
extern "C-unwind" fn unwind_callback() {
    panic!("unwinding is part of this ABI");
}
extern "Rust" fn rust_callback() {
    panic!("the Rust ABI permits unwinding");
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/ffi.rs"), source);
    let ffi: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-FFI-UNWIND-BOUNDARY")
        .collect();

    assert_eq!(ffi.len(), 1);
    assert_eq!(ffi[0].line, 2);
    assert!(ffi[0].message.contains(".unwrap()"));
}

#[test]
fn ast_lock_order_rule_requires_opposite_live_guard_order() {
    let source = r#"
struct Store {
    first: Mutex<()>,
    second: Mutex<()>,
}

impl Store {
    async fn first_then_second(&self) {
        let _first = self.first.lock().await;
        let _second = self.second.lock().await;
    }

    async fn second_then_first(&self) {
        let second = self.second.lock().await;
        let _first = self.first.lock().await;
        drop(second);
    }

    async fn release_between(&self) {
        let first = self.first.lock().await;
        drop(first);
        let _second = self.second.lock().await;
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/store.rs"), source);
    let lock_orders: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-LOCK-ORDER-CYCLE")
        .collect();

    assert_eq!(lock_orders.len(), 1);
    assert!(lock_orders[0].message.contains("first_then_second"));
    assert!(lock_orders[0].message.contains("second_then_first"));
}

#[test]
fn detects_lint_suppressions_by_scope_and_reason() {
    let source = r##"
#![allow(
    clippy::print_stderr,
    reason = "prints a test diagnostic",
)]

#[cfg_attr(test, cfg_attr(unix, allow(dead_code)))]
mod helper {}

#[allow(warnings, reason = "test output")]
fn hides_whole_group() {}

#[allow(clippy::print_stdout, reason = " ")]
fn writes_stdout() {}

#[expect(unfulfilled_lint_expectations, reason = "silence stale expectations")]
fn hides_stale_expectations() {}

#[allow(unreachable_code)]
fn hides_unreachable() {}

#[expect(clippy::print_stderr, reason = "stdout is reserved for an evidence record")]
fn documented_exception() {}

#[allow(clippy::too_many_arguments, reason = "fixed callback signature")]
fn documented_allow() {}

#[warn(clippy::print_stderr)]
fn visible() {}
// #[allow(clippy::print_stderr)]
const TEXT: &str = "#[allow(clippy::print_stderr)]";
"##;
    let findings = rustok_doctor::scan_source(Path::new("tests/postgres.rs"), source);
    let suppressions: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-LINT-SUPPRESSION")
        .map(|f| f.line)
        .collect();
    assert_eq!(suppressions, [2, 10, 13, 16, 19]);
    let broad_dead_code = findings.iter().find(|f| f.pattern_id == "P-DEAD-TWIN");
    assert_eq!(broad_dead_code.map(|f| f.line), Some(7));
    assert!(
        findings
            .iter()
            .filter(|f| f.pattern_id == "P-LINT-SUPPRESSION")
            .all(|f| f.evidence == rustok_doctor::Evidence::Ast
                && f.confidence == rustok_doctor::Confidence::Heuristic)
    );
}

#[test]
fn reports_test_skips_that_exit_successfully() {
    let source = r#"
#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn database_scenario() -> TestResult<()> {
        let Some(database) = set_up()? else {
            eprintln!("database unavailable; skipping scenario");
            return Ok(());
        };
        run(database).await
    }

    fn set_up() -> TestResult<Option<Database>> {
        if let Some(url) = database_url() {
            return connect(url).map(Some);
        } else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("database URL missing; skipping setup");
            }
            return Ok(None);
        }
    }

    #[test]
    #[ignore = "requires PostgreSQL"]
    fn configured_test() -> TestResult<()> {
        let Some(database) = open() else {
            eprintln!("database unavailable");
            return Err(DatabaseError);
        };
        run_scenario(database)
    }

    #[test]
    fn checks_skipped_records() -> TestResult<()> {
        assert_eq!(count("skipped"), 2);
        Ok(())
    }
}

fn production() -> Result<(), DatabaseError> {
    if optional_feature_disabled() {
        tracing::info!("skipping optional feature");
        return Ok(());
    }
    run_optional_feature()
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let skips: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TEST-SKIP-AS-PASS")
        .collect();
    assert_eq!(skips.iter().map(|f| f.line).collect::<Vec<_>>(), [8, 21]);
    assert!(skips[0].message.contains("line 7"));
    assert!(skips[0].message.contains("return Ok(())"));
    assert!(skips[1].message.contains("line 19"));
    assert!(skips[1].message.contains("return Ok(None)"));
    assert!(
        skips[1]
            .suggested_fix
            .as_deref()
            .unwrap()
            .contains("--show-output")
    );
    assert!(
        findings
            .iter()
            .any(|f| f.pattern_id == "P-LINT-SUPPRESSION" && f.line == 17)
    );
}

#[test]
fn ast_rust_engineering_reports_borrowed_clone_and_owned_conversion_candidates() {
    let source = r#"
fn run(value: String, bytes: &[u8]) {
    consume(&value.clone());
    consume(&value.to_owned());
    consume(&bytes.to_vec());
    consume(value.to_owned().as_str());
    consume(bytes.to_vec().as_slice());
    consume(value.clone().as_ref());
    consume(value.clone());
    consume(value.to_owned());
    consume(value.to_owned().into_bytes());
    consume(value.to_owned().len());
    consume(&value);
}
fn format_error(error: impl std::fmt::Display) {
    consume(error.to_string().as_str());
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/ownership.rs"), source);

    let clones: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNNECESSARY-CLONE")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(clones, [3, 8]);

    let owned: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNNECESSARY-OWNED-CONVERSION")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(owned, [4, 5, 6, 7]);
}

#[test]
fn temporary_format_append_is_owned_by_clippy() {
    let source = r#"
fn run(output: &mut String, id: u64) {
    output.push_str(&format!("id={id}"));
    *output += &format!(":{id}");
    let message = format!("standalone {id}");
    output.push_str(&message);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/formatting.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-STRING-FORMAT-ALLOCATION")
        .map(|finding| finding.line)
        .collect();
    assert!(lines.is_empty());
}

#[test]
fn ast_rust_engineering_reports_front_removal_only_inside_loops() {
    let source = r#"
fn run(items: &mut Vec<u32>, count: usize) {
    for _ in 0..count {
        items.remove(0);
    }
    items.remove(0);
    for _ in 0..count {
        items.remove(1);
        custom.remove(0, key);
        custom.remove::<Key>(0);
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/queue.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-VEC-FRONT-REMOVE")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [4]);
}

#[test]
fn ast_rust_engineering_reports_negated_contains_key_then_same_map_insert() {
    let source = r#"
fn run(map: &mut HashMap<String, Value>, other: &mut HashMap<String, Value>, key: String, value: Value) {
    if !map.contains_key(&key) {
        map.insert(key.clone(), value.clone());
    }
    if !other.contains_key(&key) {
        map.insert(key, value);
    }
    if map.contains_key("existing") {
        map.insert("existing".into(), Value::default());
    }
    map.entry("entry").or_insert(Value::default());
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/map.rs"), source);
    let candidates: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-HASHMAP-DOUBLE-LOOKUP")
        .collect();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].line, 3);
}

#[test]
fn ast_rust_engineering_reports_redundant_collection_indirection_and_linked_lists() {
    let source = r#"
struct Node;
struct Store {
    vector: Box<Vec<u8>>,
    text: Box<String>,
    nodes: Vec<Box<Node>>,
    recursive: Box<Node>,
}
fn run() {
    let boxed = Box::new(Vec::<u8>::new());
    let list = std::collections::LinkedList::<u8>::new();
    let queue = VecDeque::<u8>::new();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/layout.rs"), source);
    let boxes: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNNECESSARY-BOXING")
        .collect();
    assert_eq!(boxes.len(), 4);
    let linked: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-LINKEDLIST-LOCALITY")
        .collect();
    assert_eq!(linked.len(), 1);
}

#[test]
fn ast_rust_engineering_reviews_unsafe_memory_operations_and_safety_comments() {
    let source = r#"
fn run() {
    // SAFETY: the source and destination have equal valid u32 representations.
    let value = unsafe { std::mem::transmute::<u32, u32>(1) };
    let initialized = unsafe { maybe_uninit.assume_init() };
    let zero: u32 = unsafe { std::mem::zeroed() };
    let pinned = unsafe { std::pin::Pin::new_unchecked(&mut value) };
    let projected = unsafe { pinned.as_mut().get_unchecked_mut() };
    let ordinary = u32::from_le_bytes([0, 0, 0, 1]);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/unsafe_memory.rs"), source);

    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-TRANSMUTE-OVERUSE")
            .count(),
        1
    );
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-MAYBEUNINIT-PROOF")
            .count(),
        1
    );
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-ZEROED-INVALID-TYPE")
            .count(),
        1
    );
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-PIN-UNSAFE-PROJECTION")
            .count(),
        2
    );

    let unsafe_blocks: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNSAFE-BLOCK-INVARIANT")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(unsafe_blocks, [5, 6, 7, 8]);
    assert!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id.starts_with("P-RUST-"))
            .all(|finding| finding.evidence == rustok_doctor::Evidence::Ast
                && finding.confidence == rustok_doctor::Confidence::Heuristic)
    );
}

#[test]
fn ast_rust_engineering_does_not_treat_slice_get_unchecked_mut_as_pin_projection() {
    let source = r#"
fn run(slice: &mut [u8]) {
    let _ = unsafe { slice.get_unchecked_mut(0) };
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/slice.rs"), source);
    assert!(
        findings
            .iter()
            .all(|finding| finding.pattern_id != "P-RUST-PIN-UNSAFE-PROJECTION")
    );
}

#[test]
fn ast_rust_engineering_accepts_safety_comments_inside_unsafe_blocks() {
    let source = r#"
fn run(pointer: *const u32) -> u32 {
    unsafe {
        // SAFETY: caller guarantees a valid, aligned pointer to one u32.
        *pointer
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/documented_unsafe.rs"), source);
    assert!(
        findings
            .iter()
            .all(|finding| finding.pattern_id != "P-RUST-UNSAFE-BLOCK-INVARIANT")
    );
}

#[test]
fn ast_rust_engineering_skips_test_only_scopes_and_ignores_comments_and_strings() {
    let source = r##"
const TEXT: &str = "value.clone() &format!(\"x\") std::mem::transmute(1)";
#[cfg(test)]
mod tests {
    fn fixture(value: String) {
        consume(&value.clone());
        let _ = unsafe { std::mem::zeroed::<u32>() };
    }
}
fn production(value: String) {
    consume(&value);
}
"##;
    let findings = rustok_doctor::scan_source(Path::new("src/production.rs"), source);
    assert!(
        findings
            .iter()
            .all(|finding| finding.pattern_id != "P-RUST-UNNECESSARY-CLONE"
                && finding.pattern_id != "P-RUST-ZEROED-INVALID-TYPE")
    );
}

#[test]
fn ast_rust_engineering_reports_owned_deserialization_with_borrowed_input() {
    let source = r#"
fn parse_owned<T: serde::de::DeserializeOwned>(input: &[u8]) -> Result<T, Error> {
    decode(input)
}
fn parse_where<T>(input: &str) -> Result<T, Error>
where
    T: for<'de> serde::de::Deserialize<'de>,
{
    decode(input)
}
fn parse_borrowed<'de, T: serde::de::Deserialize<'de>>(input: &'de [u8]) -> Result<T, Error> {
    decode(input)
}
fn parse_owned_buffer<T: serde::de::DeserializeOwned>(input: Vec<u8>) -> Result<T, Error> {
    decode(&input)
}
fn inspect<T: serde::de::DeserializeOwned>(input: &[u8]) -> Result<(), Error> {
    decode::<T>(input).map(drop)
}
fn parse_mut<T: serde::de::DeserializeOwned>(input: &mut [u8]) -> Result<T, Error> {
    decode(&*input)
}
fn parse_owned_string<T: serde::de::DeserializeOwned>(input: &String) -> Result<T, Error> {
    decode(input.as_str())
}
fn parse_owned_vec_ref<T: serde::de::DeserializeOwned>(input: &Vec<u8>) -> Result<T, Error> {
    decode(input.as_slice())
}
fn parse_non_equivalent_higher_ranked_bound<T>(input: &[u8]) -> Result<T, Error>
where
    T: for<'de> serde::de::Deserialize<'static>,
{
    decode(input)
}
struct Parser;
impl Parser {
    fn parse_from_self<T: serde::de::DeserializeOwned>(&self) -> Result<T, Error> {
        decode(self)
    }
    fn parse_from_typed_input<T: serde::de::DeserializeOwned>(
        &self,
        input: &str,
    ) -> Result<T, Error> {
        decode(input)
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/serde_zero_copy.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-ZERO-COPY-OPPORTUNITY")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [2, 5, 23, 26, 40]);
    assert!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-ZERO-COPY-OPPORTUNITY")
            .all(
                |finding| finding.confidence == rustok_doctor::Confidence::Heuristic
                    && finding.evidence == rustok_doctor::Evidence::Ast
            )
    );
}

#[test]
fn ast_rust_engineering_reports_box_leak_but_not_other_box_ownership_transfers() {
    let source = r#"
fn run(value: String) {
    let leaked = Box::leak(Box::new(value));
    let leaked_again = std::boxed::Box::leak(Box::new(String::from("value")));
    let raw = Box::into_raw(Box::new(String::from("raw")));
    let owned = custom::leak(String::from("owned"));
    let custom_box = custom::Box::leak(value);
    let allocated = alloc::boxed::Box::leak(Box::new(value));
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/lifetime.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-LIFETIME-ESCAPE-HACK")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [3, 4, 8]);
}

#[test]
fn ast_rust_engineering_reports_packed_structs_and_unions_only() {
    let source = r#"
#[repr(packed)]
struct Packed {
    byte: u8,
    word: u32,
}
#[repr(C, packed(2))]
struct PackedC {
    word: u16,
    tail: u32,
}
#[repr(C)]
struct NaturallyAligned {
    byte: u8,
    word: u32,
}
#[repr(align(64))]
struct CacheAligned {
    word: u64,
}
#[repr(C, packed)]
union PackedUnion {
    word: u32,
    bytes: [u8; 4],
}
#[cfg(test)]
#[repr(packed)]
struct TestOnlyPacked {
    value: u32,
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/layout.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-PACKED-LAYOUT-MISUSE")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [2, 7, 21]);
    assert!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-PACKED-LAYOUT-MISUSE")
            .all(
                |finding| finding.confidence == rustok_doctor::Confidence::Heuristic
                    && finding.evidence == rustok_doctor::Evidence::Ast
            )
    );
}

#[test]
fn json_digest_reviews_only_buffers_consumed_by_sha256() {
    let source = r#"
use sha2::{Digest, Sha256};
fn direct(value: &Value) -> Result<String, Error> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?))) // report here
}
fn named(value: &Value) -> Result<String, Error> {
    let encoded = serde_json::to_vec(value).map_err(convert)?; // report here
    Ok(hex::encode(Sha256::digest(encoded)))
}
struct Owner;
impl Owner {
    fn chained(&self) -> Result<String, Error> {
        let bytes = serde_json::to_vec(self).map_err(convert)?; // report here
        Ok(Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect())
    }
    fn formatted(&self) -> Result<String, Error> {
        let bytes = serde_json::to_vec(self)?; // report here
        Ok(format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
    }
}
fn explicit(value: &Value) -> Result<String, Error> {
    Ok(hex::encode(sha2::Sha256::digest(serde_json::to_vec(value)?))) // report here
}
fn reused(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    store(&bytes)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}
fn borrowed(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}
fn custom(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    Ok(hex::encode(custom::Sha256::digest(bytes)))
}
fn shadowed(value: &Value) -> Result<String, Error> {
    use custom::Sha256;
    let bytes = serde_json::to_vec(value)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}
fn generic<Sha256>(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}
#[cfg(test)]
mod tests {
    fn fixture(value: &Value) -> Result<String, Error> {
        let bytes = serde_json::to_vec(value)?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/json_digest.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("// report here"))
        .map(|(index, _)| index + 1)
        .collect();
    assert_eq!(actual, expected);
    let unimported = "fn digest(value: &Value) -> Result<String, Error> { Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?))) }";
    assert!(
        !rustok_doctor::scan_source(Path::new("src/no_import.rs"), unimported)
            .iter()
            .any(|f| f.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
    );
}

#[test]
fn stateful_json_digest_requires_single_use_and_finalization() {
    let source = r#"
use sha2::{Digest, Sha256};
const DOMAIN: &[u8] = b"domain";
fn digest(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(bytes);
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/stateful_digest.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [5]);
    let no_prefix = source.replace("    hasher.update(DOMAIN);\n", "").replace(
        "format!(\"sha256:{}\", hex::encode(hasher.finalize()))",
        "hex::encode(hasher.finalize())",
    );
    assert_eq!(scan(&no_prefix), [5]);
    for (before, after) in [
        ("hasher.update(bytes);", "hasher.update(&bytes);"),
        (
            "hasher.update(bytes);",
            "audit(&bytes); hasher.update(bytes);",
        ),
        (
            "hasher.update(bytes);",
            "hasher.update(bytes); observe!(bytes);",
        ),
        (
            "hasher.update(bytes);",
            "hasher.update(bytes); let deferred = || other();",
        ),
        ("hasher.update(DOMAIN);", "hasher.update(other());"),
        ("hasher.update(DOMAIN);", "hasher.update(bytes.clone());"),
        ("let bytes =", "let mut bytes ="),
        ("let bytes =", "let DOMAIN = other(); let bytes ="),
        ("value: &Value", "DOMAIN: &[u8], value: &Value"),
        ("Sha256::new()", "custom::Sha256::new()"),
        ("hasher.finalize()", "other.finalize()"),
        ("sha256:{}", "sha256:{bytes:?}:{}"),
        ("fn digest", "#[cfg(feature = \"extra\")] fn digest"),
        ("let mut hasher", "use custom::Sha256; let mut hasher"),
    ] {
        assert!(
            scan(&source.replace(before, after)).is_empty(),
            "{before} -> {after}"
        );
    }
}

#[test]
fn stateful_json_digest_reviews_inline_and_named_digest_result() {
    let source = r#"
use sha2::{Digest, Sha256};
fn inline(value: &Value) -> Result<String, Error> {
    let mut hasher = Sha256::new();
    hasher.update(b"schema:v1:");
    hasher.update(serde_json::to_vec(value)?); // report
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}
fn named(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value).map_err(convert)?; // report
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/digest_consumers.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [6, 10]);
    let no_prefix = source.replace("    hasher.update(b\"schema:v1:\");\n", "");
    assert_eq!(scan(&no_prefix), [5, 9]);
    for (before, after) in [
        ("hasher.update(b\"schema:v1:\");", "hasher.update(other());"),
        (
            "hasher.update(serde_json::to_vec(value)?);",
            "hasher.update(&serde_json::to_vec(value)?);",
        ),
        (
            "hasher.update(serde_json::to_vec(value)?);",
            "hasher.update(serde_json::to_vec(value)?); inspect(&hasher);",
        ),
        (
            "hex::encode(hasher.finalize())",
            "hex::encode(other.finalize())",
        ),
        (
            "let mut hasher = Sha256::new();",
            "use other::Sha256; let mut hasher = Sha256::new();",
        ),
        ("fn inline", "#[cfg(feature = \"optional\")] fn inline"),
        ("sha256:{}", "sha256:{name}:{}"),
    ] {
        assert_eq!(
            scan(&source.replace(before, after)),
            [10],
            "{before} -> {after}"
        );
    }
    for (before, after) in [
        ("Sha256::digest(bytes)", "Sha256::digest(&bytes)"),
        ("Sha256::digest(bytes)", "custom::Sha256::digest(bytes)"),
        ("let digest =", "audit(&bytes); let digest ="),
        ("let digest =", "let mut digest ="),
        ("let digest =", "use other::Sha256; let digest ="),
        ("Ok(digest.iter()", "Ok(other.iter()"),
        ("Ok(digest.iter()", "inspect(&digest); Ok(digest.iter()"),
        ("fn named", "#[cfg(feature = \"optional\")] fn named"),
    ] {
        assert_eq!(
            scan(&source.replace(before, after)),
            [6],
            "{before} -> {after}"
        );
    }
}

#[test]
fn json_digest_file_local_helper_requires_exact_body_and_unshadowed_call() {
    let source = r#"
use sha2::{Digest, Sha256};
fn hash_it(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}
fn caller(value: &Value) -> Result<String, Error> {
    let data = serde_json::to_vec(value).map_err(convert)?;
    Ok(hash_it(&data))
}
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/local_digest.rs"), source)
            .into_iter()
            .filter(|finding| {
                finding.rule_name == "JSON Buffer Materialized Only for a SHA-256 Digest"
            })
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [7]);
    assert_eq!(
        scan(&source.replace(
            r#"Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()"#,
            "hex::encode(Sha256::digest(bytes))"
        )),
        [7]
    );
    for (before, after) in [
        ("fn hash_it", "pub fn hash_it"),
        ("fn hash_it", r#"#[cfg(feature = "other")] fn hash_it"#),
        ("bytes: &[u8]", "bytes: &[u16]"),
        ("Sha256::digest(bytes)", "custom::Sha256::digest(bytes)"),
        ("{byte:02x}", "{byte:02x}{bytes:?}"),
        (
            "Sha256::digest(bytes)",
            "inspect(bytes); Sha256::digest(bytes)",
        ),
        ("let data =", "let hash_it = other; let data ="),
        (
            "let data =",
            r#"#[cfg(feature = "other")] let hash_it = other; let data ="#,
        ),
        ("let data =", "introduce_binding!(); let data ="),
        ("value: &Value", "hash_it: FnPtr, value: &Value"),
        ("Ok(hash_it(&data))", "Ok(other(&data))"),
        ("Ok(hash_it(&data))", "Ok(hash_it(&mut data))"),
        ("Ok(hash_it(&data))", "inspect(&data); Ok(hash_it(&data))"),
        ("Ok(hash_it(&data))", "Ok(crate::hash_it(&data))"),
    ] {
        assert!(
            scan(&source.replace(before, after)).is_empty(),
            "{before} -> {after}"
        );
    }
}

#[test]
fn json_fingerprint_reviews_defaulted_serialization_only_at_return() {
    let source = r#"
use crate::{ProjectHash, Other};
impl Baseline {
    fn computed_hash(&self) -> String {
        let bytes = serde_json::to_vec(&self.snapshot).unwrap_or_default();
        ProjectHash::from_bytes(&bytes).hex()
    }
}
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/runtime_scenario_release.rs"), source)
            .into_iter()
            .filter(|finding| {
                finding.pattern_id == "P-ANTI-SWALLOW"
                    && finding.rule_name == "Serialization Failure Replaced by Ordinary Fingerprint"
            })
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [5]);
    assert_eq!(scan(&source.replace("use crate::", "use fly::")), [5]);
    for (before, after) in [
        (".unwrap_or_default()", "?"),
        (".unwrap_or_default()", ".ok()?"),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "store(&bytes); ProjectHash::from_bytes(&bytes).hex()",
        ),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "ProjectHash::from_bytes(&mut bytes).hex()",
        ),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "ProjectHash::from_bytes(&bytes).hex(); other()",
        ),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "let alias = &bytes; ProjectHash::from_bytes(alias).hex()",
        ),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "let hidden = || consume(&bytes); ProjectHash::from_bytes(&bytes).hex()",
        ),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "observe!(bytes); ProjectHash::from_bytes(&bytes).hex()",
        ),
        (
            "ProjectHash::from_bytes(&bytes).hex()",
            "ProjectHash::from_bytes(&bytes).to_string()",
        ),
        (
            "use crate::{ProjectHash, Other};",
            "use other::{ProjectHash, Other};",
        ),
        ("let bytes =", "use other::ProjectHash; let bytes ="),
        ("impl Baseline", "impl<ProjectHash> Baseline"),
        (
            "fn computed_hash",
            "#[cfg(feature = \"optional\")] fn computed_hash",
        ),
    ] {
        assert!(
            scan(&source.replace(before, after)).is_empty(),
            "{before} -> {after}"
        );
    }
    let fail_closed = r#"
use fly::ProjectHash;
fn computed_hash(value: &Value) -> String {
    match serde_json::to_vec(value).ok() {
        Some(bytes) => ProjectHash::from_bytes(&bytes).hex(),
        None => String::new(),
    }
}
"#;
    assert!(scan(fail_closed).is_empty());
    let concrete_value = r#"
use sha2::{Digest, Sha256};
fn digest_value(value: &serde_json::Value) -> String {
    let encoded = serde_json::to_vec(value).unwrap_or_default();
    let digest = Sha256::digest(&encoded);
    format!("sha256:{}", hex::encode(digest))
}
"#;
    assert!(scan(concrete_value).is_empty());
    let mixed = format!(
        "{source}{}",
        r#"
use sha2::{Digest, Sha256};
fn stateful(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    Ok(hex::encode(hasher.finalize()))
}
fn formatted(value: &Value) -> Result<String, Error> {
    let bytes = serde_json::to_vec(value)?;
    let digest = Sha256::digest(bytes);
    Ok(hex::encode(digest))
}
fn helper(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn via_helper(value: &Value) -> Result<String, Error> {
    let encoded = serde_json::to_vec(value)?;
    Ok(helper(&encoded))
}
fn size(value: &Value) -> Result<u64, Error> {
    let encoded = serde_json::to_vec(value)?;
    u64::try_from(encoded.len()).map_err(storage_error)
}
fn guard(value: &Value, limit: &Limit) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() as u64 > limit.max_bytes { return Err(Error::TooLarge); }
    Ok(())
}
"#
    );
    let findings = rustok_doctor::scan_source(Path::new("src/mixed_digest.rs"), &mixed);
    assert_eq!(
        findings
            .iter()
            .filter(|f| f.rule_name == "Serialization Failure Replaced by Ordinary Fingerprint")
            .count(),
        1
    );
    assert_eq!(
        findings
            .iter()
            .filter(|f| f.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
            .count(),
        5
    );
}

#[test]
fn checked_json_byte_count_requires_single_visible_use() {
    let source = r#"
fn size(value: &Value) -> Result<u64, Error> {
    let encoded = serde_json::to_vec(value).map_err(storage_error)?;
    u64::try_from(encoded.len()).map_err(|_| Error::Overflow)
}
fn copy(records: &[Record]) -> Result<(), Error> {
    for record in records {
        let encoded = serde_json::to_string(&record.value).map_err(storage_error)?;
        let size = u64::try_from(encoded.len()).map_err(storage_error)?;
        if let Some(existing) = find(record)? {
            let stored: u64 = existing.read::<u64>()?;
            if stored != size { return Err(Error::Conflict); }
        } else {
            write(vec![record.key.clone(), size.to_string()])?;
        }
    }
    Ok(())
}
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/counts.rs"), source)
            .into_iter()
            .filter(|finding| {
                finding.rule_name == "JSON Buffer Retained Only for a Checked Byte Count"
            })
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [3, 8]);
    for (before, after) in [
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "write(vec![encoded, size.to_string()])?",
        ),
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "write(vec![r#encoded, size.to_string()])?",
        ),
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "write(vec![other!(), size.to_string()])?",
        ),
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "opaque!(encoded)",
        ),
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "write(r#encoded)?",
        ),
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "write(encoded.len())?",
        ),
        (
            "write(vec![record.key.clone(), size.to_string()])?",
            "let nested = async { consume(encoded); }",
        ),
        ("let size =", "audit(&encoded); let size ="),
        ("let size =", "#[cfg(feature = \"optional\")] let size ="),
    ] {
        assert_eq!(
            scan(&source.replace(before, after)),
            [3],
            "{before} -> {after}"
        );
    }
    let reused = source.replace("Error::Overflow)", "Error::with_payload(encoded))");
    assert_eq!(scan(&reused), [8]);
}

#[test]
fn cast_json_size_guard_requires_single_visible_use() {
    let source = r#"
async fn dispatch(body: Value, http: &Limit) -> Result<Value, Error> {
    let body_bytes = serde_json::to_vec(&body).map_err(convert)?;
    if body_bytes.len() as u64 > http.max_body_bytes {
        return Err(Error::TooLarge);
    }
    let output = executor.dispatch(serde_json::json!({"body": body})).await?;
    let output_bytes = serde_json::to_vec(&output).map_err(convert)?;
    if output_bytes.len() as u64 > http.max_output_bytes {
        return Err(Error::TooLarge);
    }
    Ok(output)
}
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/dispatch_guard.rs"), source)
            .into_iter()
            .filter(|finding| finding.rule_name == "JSON Buffer Retained Only for a Size Guard")
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(source), [3, 8]);
    assert_eq!(scan(&source.replace("as u64", "as\n        u64")), [3, 9]);
    for (before, after) in [
        (r#"{"body": body}"#, r#"{"body": body_bytes}"#),
        (r#"{"body": body}"#, r#"{"body": r#body_bytes}"#),
        (r#"{"body": body}"#, r#"{"body": other!()}"#),
        ("let output =", "audit(&body_bytes); let output ="),
        ("let output =", "opaque!(body_bytes); let output ="),
        ("body_bytes.len() as u64", "body_bytes.len() as u32"),
        ("http.max_body_bytes", "other_limit()"),
    ] {
        assert_eq!(
            scan(&source.replace(before, after)),
            [8],
            "{before} -> {after}"
        );
    }
    let retained = source.replace("Ok(output)", "Ok(output_bytes)");
    assert_eq!(scan(&retained), [3]);
    let conditional = source.replace(
        "async fn dispatch",
        "#[cfg(feature = \"optional\")]\nasync fn dispatch",
    );
    assert!(scan(&conditional).is_empty());
}

#[test]
fn checked_json_byte_count_keeps_late_candidates_in_bounded_batch() {
    let mut source = String::new();
    for index in 0..48 {
        use std::fmt::Write as _;
        writeln!(
            source,
            "fn count_{index}(value: &Value) -> Result<u64, Error> {{"
        )
        .unwrap();
        source.push_str(&"    1;\n".repeat(100));
        source.push_str(
            "    let bytes = serde_json::to_vec(value)?; // report\n    u64::try_from(bytes.len()).map_err(size_error)\n}\n",
        );
    }
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/count_batch.rs"), &source)
        .into_iter()
        .filter(|finding| finding.rule_name == "JSON Buffer Retained Only for a Checked Byte Count")
        .map(|finding| finding.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    assert_eq!(expected.len(), 48);
    assert_eq!(actual, expected);
}

#[test]
fn json_flow_candidate_limit_preserves_admitted_roots_and_direct_reviews() {
    use std::fmt::Write as _;

    let mut source = String::from("use sha2::Sha256;\n");
    for index in 0..64 {
        writeln!(
            source,
            "fn count_{index}(value: &Value) -> Result<u64, Error> {{\n    let bytes = serde_json::to_vec(value)?; // admitted\n    u64::try_from(bytes.len()).map_err(size_error)\n}}",
        )
        .unwrap();
    }
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/large_json_batch.rs"), source)
            .into_iter()
            .filter(|finding| {
                finding.rule_name == "JSON Buffer Retained Only for a Checked Byte Count"
            })
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// admitted").then_some(index + 1))
        .collect();
    assert_eq!(scan(&source), expected);

    // Crossing the file admission ceiling must not erase already
    // supported roots, including when later roots use another family.
    source.push_str(
        "fn overflow(value: &Value) -> Result<u64, Error> {\n    let bytes = serde_json::to_vec(value)?;\n    u64::try_from(bytes.len()).map_err(size_error)\n}\n",
    );
    source.push_str(
        "fn named(value: &Value) -> Result<String, Error> {\n    let bytes = serde_json::to_vec(value)?;\n    let digest = Sha256::digest(bytes);\n    Ok(hex::encode(digest))\n}\n",
    );
    source.push_str(
        "fn direct(value: &Value) -> Result<String, Error> {\n    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?))) // direct\n}\n",
    );
    assert_eq!(scan(&source), expected);
    let direct: Vec<_> = rustok_doctor::scan_source(Path::new("src/large_json_batch.rs"), &source)
        .into_iter()
        .filter(|finding| finding.rule_name == "JSON Buffer Materialized Only for a SHA-256 Digest")
        .map(|finding| finding.line)
        .collect();
    let direct_line = source
        .lines()
        .position(|line| line.contains("// direct"))
        .unwrap()
        + 1;
    assert_eq!(direct, [direct_line]);
}

#[test]
fn selected_json_flow_ignores_unrelated_nested_execution_roots() {
    // The ordinary discovery traversal has a depth ceiling. An unrelated
    // deeply nested expression preceding a selected file-root function
    // should not prevent the independent single-use proof.
    let mut source = String::from("fn unrelated() { let _ = ");
    source.push_str(&"{ ".repeat(50));
    source.push('0');
    source.push_str(&" }".repeat(50));
    source.push_str("; }\n");
    source.push_str(
        "fn count(value: &Value) -> Result<u64, Error> {\n    let bytes = serde_json::to_vec(value)?; // review\n    u64::try_from(bytes.len()).map_err(size_error)\n}\n",
    );
    let found: Vec<_> = rustok_doctor::scan_source(Path::new("src/unrelated_depth.rs"), &source)
        .into_iter()
        .filter(|finding| finding.rule_name == "JSON Buffer Retained Only for a Checked Byte Count")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(found, [3]);
}

#[test]
fn json_string_size_review_preserves_retained_bytes() {
    let source = r#"
fn direct(value: &Value) -> Result<usize, Error> {
    Ok(serde_json::to_string(value).map_err(convert)?.len()) // report
}
fn mapped(value: &Value) -> Result<usize, Error> {
    serde_json::to_string(value).map(|text| text.len()).map_err(convert) // report
}
fn guarded(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_string(value)?; // report
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    Ok(())
}
fn retained(value: &Value) -> Result<String, Error> {
    let encoded = serde_json::to_string(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    Ok(encoded)
}
fn transmitted(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_string(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    send(&encoded)?;
    Ok(())
}
fn chars(value: &Value) -> Result<usize, Error> {
    Ok(serde_json::to_string(value)?.chars().count())
}
fn other(value: &Value) -> Result<usize, Error> {
    Ok(custom::to_string(value)?.len())
}
fn digest(value: &Value) -> Result<Digest, Error> {
    Ok(sha2::Sha256::digest(serde_json::to_string(value)?))
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/string_size.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn allocating_sort_key_reviews_flat_tuple_string_components() {
    let source = r#"
fn sorted() {
    entries.sort_by_key(|entry| (entry.id, entry.direction.as_str().to_string())); // report
    entries.sort_by_key(|entry| { (entry.id, entry.account_code.as_str().to_string(), entry.sequence) }); // report
    entries.sort_unstable_by_key(|entry| entry.name.to_string()); // report
    entries.sort_by_key(|entry| (entry.id, entry.direction.as_str()));
    entries.sort_by_cached_key(|entry| (entry.id, entry.direction.as_str().to_string()));
    entries.sort_by_key(|entry| (entry.id, other.direction.as_str().to_string()));
    entries.sort_by_key(|entry| { observe(entry); (entry.id, entry.direction.as_str().to_string()) });
    entries.sort_by_key(|entry| (entry.id, entry.currency_code.clone()));
    entries.sort_by_key(|entry| (entry.id, compute(entry.direction).to_string()));
    entries.sort_by_key(|entry| (entry.id, (entry.direction.as_str().to_string(), entry.rank)));
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/sort_key.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-ALLOCATING-SORT-KEY")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn named_json_buffer_size_guard_requires_bounded_length_only_uses() {
    let source = r#"
fn first(value: &Value, max: usize) -> Result<(), Error> {
    let length_only = serde_json::to_vec(value).map_err(convert)?;
    if length_only.len() > max { return Err(Error::Limit(format!("maximum {max}"))); }
    Ok(())
}
fn second(value: Value) -> Result<Value, Error> {
    let measured = serde_json::to_vec(&value)?;
    if measured.len() > MAX { return Err(Error::TooLarge); }
    validate(&value)?;
    Ok(value)
}
fn combined(value: &Value) -> Result<(), Error> {
    let measured_with_depth = serde_json::to_vec(value)?;
    if measured_with_depth.len() > MAX || depth(value) > MAX_DEPTH { return Err(Error::TooLarge); }
    Ok(())
}
fn explicit_capture(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::Limit(format!("{:?}", encoded))); }
    Ok(())
}
fn retained(value: &Value) -> Result<Vec<u8>, Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    Ok(encoded)
}
fn transmitted(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    send(&encoded)?;
    Ok(())
}
fn captured(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::Limit(format!("{encoded:?}"))); }
    Ok(())
}
fn opaque_macro(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    custom_macro!();
    Ok(())
}
fn deferred(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    let later = || encoded.len();
    Ok(())
}
fn shadowed(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    let encoded = other();
    Ok(())
}
fn unknown(value: &Value) -> Result<(), Error> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() > MAX { log(); }
    Ok(())
}
fn other_serializer(value: &Value) -> Result<(), Error> {
    let encoded = custom::to_vec(value)?;
    if encoded.len() > MAX { return Err(Error::TooLarge); }
    Ok(())
}
"#;
    let mut source = source.to_owned();
    source.push_str("fn exhausted(value: &Value) -> Result<(), Error> {\nlet encoded = serde_json::to_vec(value)?;\nif encoded.len() > MAX { return Err(Error::TooLarge); }\n");
    for _ in 0..40 {
        source.push_str("observe();\n");
    }
    source.push_str("Ok(())\n}\n");
    source.push_str("fn wide(value: &Value) -> Result<(), Error> {\nlet encoded = serde_json::to_vec(value)?;\nif encoded.len() > MAX { return Err(Error::TooLarge); }\nobserve((");
    for _ in 0..600 {
        source.push_str("0,");
    }
    source.push_str("));\nOk(())\n}\n");
    let findings = rustok_doctor::scan_source(Path::new("src/named_json_count.rs"), &source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            [
                "let length_only =",
                "let measured =",
                "let measured_with_depth =",
            ]
            .iter()
            .any(|prefix| line.trim_start().starts_with(prefix))
        })
        .map(|(line, _)| line + 1)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn json_byte_count_reviews_only_discarded_serialization_buffers() {
    let source = r#"
fn count(value: &serde_json::Value) -> Result<usize, Error> {
    let first = serde_json::to_vec(value).map(|bytes| bytes.len())?;
    let fallback = ::serde_json::to_vec(value).map_or(0, |encoded| encoded.len());
    let direct = serde_json::to_vec(value)?.len();
    let mapped_error = serde_json::to_vec(value).map_err(convert)?.len();
    let retained = serde_json::to_vec(value)?;
    send(&retained);
    let used = retained.len();
    let custom = custom::to_vec(value).map(|bytes| bytes.len());
    let non_length = serde_json::to_vec(value).map(|bytes| checksum(&bytes));
    let side_effect = serde_json::to_vec(value).map(|bytes| { write(&bytes); bytes.len() });
    let unrelated = serde_json::to_vec(value).map(|bytes| other.len());
    let other_map = serde_json::to_vec(value).map(|bytes| bytes.len() + extra());
    let bounded = serde_json::to_writer(&mut counter, value).map(|_| counter.len());
    Ok(first + fallback + direct + mapped_error + used)
}
#[cfg(test)]
fn fixture(value: &serde_json::Value) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/json_count.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            [
                "let first =",
                "let fallback =",
                "let direct =",
                "let mapped_error =",
            ]
            .iter()
            .any(|prefix| line.trim_start().starts_with(prefix))
        })
        .map(|(line, _)| line + 1)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn ast_rust_engineering_reviews_explicit_temporary_vec_collects() {
    let source = r#"
fn run(items: &[u32]) {
    let count = items.iter().collect::<Vec<_>>().len();
    let empty = items.iter().collect::<std::vec::Vec<_>>().is_empty();
    let iter = items.iter().collect::<Vec<_>>().into_iter();
    let materialized = items.iter().collect::<Vec<_>>();
    let map = items.iter().collect::<HashSet<_>>().len();
    let custom = items.iter().collect().len();
    let slice = items.iter().collect::<Vec<_>>().as_slice();
    let direct = items.iter().count();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/collection.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [3, 4, 5]);
}

#[test]
fn intermediate_collect_leaves_literal_split_length_only_to_clippy() {
    let source = r#"pub fn count_char(input: &str) -> usize {
    input.split('-').collect::<Vec<_>>().len()
}
pub fn count_text(input: &str) -> usize {
    input.split("--").collect::<Vec<_>>().len()
}
pub fn inspect_parts(input: &str) -> bool {
    let parts: Vec<_> = input.split('-').collect();
    if parts.len() == 3 && parts[0] == "start" {
        return parts[2] == "done";
    }
    false
}
pub fn join_tokens(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn retain_other_shapes(input: &str, delimiter: char) -> (usize, bool) {
    (
        input.split(delimiter).collect::<Vec<_>>().len(),
        input.split('-').collect::<Vec<_>>().is_empty(),
    )
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/lib.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [8, 15, 19, 20], "{findings:?}");
}

#[test]
fn intermediate_collect_reports_split_before_fixed_arity_and_part_use() {
    let source = r#"
fn sample(value: &str, count: usize) {
    {
        let parts: Vec<&str> = value.split('-').collect(); // report here
        if parts.len() == 3 && parts[0].len() == 4 {
            consume(parts[2]);
        }
    }
    {
        let parts = value.split(":").collect::<std::vec::Vec<_>>(); // report here
        if 2 == parts.len() || parts.len() == 3 {
            consume(parts[0]);
        }
    }
    {
        let groups = value.split('-').collect::<Vec<_>>(); // report here
        let accepted = groups.len() == 5 && groups.iter().all(|s| !s.is_empty());
    }
    {
        let pieces = value.splitn(4, '-').collect::<Vec<_>>();
        let accepted = pieces.len() == 3 && pieces.iter().all(|s| !s.is_empty());
    }
    {
        let parts = value.split('-').collect::<Vec<_>>();
        let accepted = parts.len() == 3;
    }
    {
        let pieces: custom::Vec<_> = value.split('-').collect();
        let accepted = pieces.len() == 3 && pieces.iter().all(|s| !s.is_empty());
    }
    {
        let parts = value.split('-').collect::<Vec<_>>();
        let accepted = parts.len() == count && parts.iter().all(|s| !s.is_empty());
    }
    {
        let parts = value.split('-').collect::<Vec<_>>();
        if parts.len() == 3 {
            let parts = unrelated();
            consume(parts[0]);
        }
    }
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report here").then_some(index + 1))
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/parts.rs"), source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn intermediate_collect_detects_direct_single_space_whitespace_joins() {
    let source = r#"
fn run(value: &str) {
    let report_basic = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let report_qualified = (value.split_whitespace().collect::<std::vec::Vec<&str>>()).join((" "));
    let multiline = value
        .split_whitespace()
        .collect::<Vec<_>>() // report token allocation
        .join(" ");
    let tokens = value.split_whitespace().collect::<Vec<_>>();
    let reused = tokens.join(" ");
    let different_separator = value.split_whitespace().collect::<Vec<_>>().join("-");
    let custom_separator = value.split_whitespace().collect::<Vec<_>>().join(separator);
    let custom_collection = value.split_whitespace().collect::<custom::Vec<_>>().join(" ");
    let transformed = value.split_whitespace().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let other_split = value.split(',').collect::<Vec<_>>().join(" ");
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/whitespace.rs"), source);
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            (line.contains("let report_") || line.contains("// report token allocation"))
                .then_some(index + 1)
        })
        .collect();
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-INTERMEDIATE-COLLECT")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn ast_rust_engineering_tracks_only_repeated_loop_regions() {
    let source = r#"
fn run(items: &mut Vec<u32>) {
    items.shrink_to_fit();
    for _ in { items.shrink_to_fit(); 0..2 } {
        items.shrink_to_fit();
        let later = || { items.shrink_to_fit(); items.remove(0); };
        let future = async { items.shrink_to_fit(); items.remove(0); };
        fn nested(items: &mut Vec<u32>) { items.shrink_to_fit(); items.remove(0); }
        let repeated = || { for _ in 0..2 { items.shrink_to_fit(); } };
        items.remove(0);
    }
    while { items.shrink_to_fit(); false } {}
    items.shrink_to_fit();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/buffers.rs"), source);
    let shrinks: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-REPEATED-SHRINK-TO-FIT")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(shrinks, [5, 9, 12]);
    let removals: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-VEC-FRONT-REMOVE")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(removals, [10]);
}

#[test]
fn ast_rust_engineering_reviews_local_ownership_layout_and_scalar_locks() {
    let source = r#"
fn inspect(value: String) -> usize { value.len() }
fn inspect_vec(value: Vec<u8>) -> bool { value.is_empty() }
fn transfer(value: String) -> String { value }
fn unknown(value: String) { consume(value); }
fn shadow(value: String) { let value = 3; value.to_string(); }
fn captured(value: String) { let later = move || value.len(); }
fn opaque(value: String) { log!(value); value.len(); }
pub fn api(value: String) -> usize { value.len() }
async fn future(value: String) -> usize { value.len() }
fn run() {
    let owner = std::sync::Arc::new(String::new());
    owner.as_ref();
    let immediate = std::rc::Rc::new(3).as_ref().to_owned();
    let shared = Arc::new(3);
    shared.clone();
    shared.as_ref();
}
fn stack() {
    let buffer = [0u8; 65536];
    let words: [u32; 16384] = make();
    let small = [0u8; 65535];
    let dynamic = [0u8; LIMIT];
    let heap = vec![0u8; 100000];
}
type Nested = Arc<Box<u32>>;
type Single = Arc<Mutex<Vec<u8>>>;
type Custom = custom::Arc<Box<u32>>;
type Scalar = std::sync::Mutex<bool>;
type Counter = tokio::sync::Mutex<u64>;
type Compound = Mutex<(bool, bool)>;
type Wide = Mutex<u128>;
#[repr(align(64))]
struct Aligned(u8);
#[repr(align(8))]
struct Natural(u8);
#[cfg(test)]
struct TestOnly(Arc<Box<u8>>, Mutex<bool>);
#[cfg(any(test, feature = "production"))]
struct Mixed(Arc<Box<u8>>);
#[cfg(all(test, feature = "optional"))]
struct TestConditional(Arc<Box<u8>>);
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/ownership.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-OWNED-ARGUMENT-NOT-CONSUMED",
            &["fn inspect(", "fn inspect_vec("][..],
        ),
        (
            "P-RUST-REFERENCE-COUNTING-OVERUSE",
            &["let owner =", "let immediate ="][..],
        ),
        (
            "P-RUST-LARGE-STACK-ALLOCATION",
            &["let buffer =", "let words:"][..],
        ),
        (
            "P-RUST-UNNECESSARY-NESTED-INDIRECTION",
            &["type Nested", "struct Mixed"][..],
        ),
        ("P-RUST-LOCK-FOR-ATOMIC", &[][..]),
        ("P-RUST-OVERALIGNMENT", &["#[repr(align(64))]"][..]),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_capacity_and_async_boundaries() {
    let source = r#"
type Large = smallvec::SmallVec<[u32; 256]>;
type Small = SmallVec<[u8; 1023]>;
type Unknown = SmallVec<[usize; 10000]>;
type Custom = custom::SmallVec<[u8; 2048]>;
fn buffers() {
    let mut items = Vec::new();
    for i in 0..64 { items.push(i); }
    let mut small = Vec::new();
    for i in 0..8 { small.push(i); }
    let mut conditional = Vec::new();
    for i in 0..64 { if ready(i) { conditional.push(i); } }
    for _ in 0..10 {
        let fresh = Vec::with_capacity(256);
        let text = String::with_capacity(16);
        let empty = Vec::with_capacity(0);
        let lazy = || { let delayed = Vec::with_capacity(16); };
    }
}
async fn run() {
    futures::executor::block_on(work());
    let later = || futures::executor::block_on(work());
    tokio::task::spawn_blocking(|| pollster::block_on(work())).await;
    fn sync() { pollster::block_on(work()); }
    let future = async { pollster::block_on(work()); };
    tokio::spawn(work()).await;
    tokio::task::spawn(work()).await?;
    let handle = tokio::spawn(work());
    handle.await?;
    let mut handles = Vec::new();
    for item in items {
        handles.push(tokio::spawn(work(item)));
        custom::spawn(work(item)).await;
    }
}
#[cfg(test)]
trait Fixture {
    async fn run() { pollster::block_on(work()); }
}
fn custom_methods(value: Custom) {
    let borrowed = &value.clone(3);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/capacity.rs"), source);
    for (rule, expected) in [
        ("P-RUST-SMALLVEC-OVERUSE", &["type Large"][..]),
        (
            "P-RUST-UNPLANNED-COLLECTION-GROWTH",
            &["let mut items ="][..],
        ),
        (
            "P-RUST-REUSE-HOT-ALLOCATIONS",
            &["let fresh =", "let text ="][..],
        ),
        (
            "P-RUST-BLOCK-ON-IN-ASYNC",
            &["futures::executor::block_on", "let future = async"][..],
        ),
        (
            "P-RUST-UNNECESSARY-TASK-SPAWN",
            &[
                "tokio::spawn(work()).await",
                "tokio::task::spawn(work()).await",
            ][..],
        ),
        (
            "P-RUST-UNBOUNDED-TASK-FANOUT",
            &["handles.push(tokio::spawn"][..],
        ),
        ("P-RUST-UNNECESSARY-CLONE", &[][..]),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_api_and_async_mutex_candidates() {
    let source = r#"
fn dispatch(mode: &str) -> u8 {
    match mode { // finite dispatch candidate
        "read" => 1,
        "write" => 2,
        "delete" => 3,
        _ => 0,
    }
}
fn parse(value: &str) -> u8 {
    match value { "yes" => 1, "no" => 2, _ => 0 }
}
fn guarded(mode: &str) -> u8 {
    match mode { "read" if enabled() => 1, "write" => 2, "delete" => 3, _ => 0 }
}
pub fn external(mode: &str) -> u8 {
    match mode { "read" => 1, "write" => 2, "delete" => 3, _ => 0 }
}
async fn count(state: &tokio::sync::Mutex<Vec<u8>>) -> usize {
    state.lock().await.len() // short lock candidate
}
async fn other(state: &custom::Mutex<Vec<u8>>) -> usize {
    state.lock().await.len()
}
async fn retain(state: &tokio::sync::Mutex<Vec<u8>>) {
    let guard = state.lock().await;
    use_guard(&guard).await;
}
async fn direct(state: &tokio::sync::Mutex<Vec<u8>>) -> bool {
    tokio::sync::Mutex::lock(state).await.is_empty()
}
fn calls() {
    execute(true, false);
    config.set(false, true);
    execute(true, 3, false);
    execute(true);
    let erased = load().map_err(|error| error.to_string());
    let retained = load().map_err(|error| DomainError::from(error));
    let unrelated = load().map_err(|error| other.to_string());
    let custom = value.clone().as_str(1);
    for item in items {
        tracing::info!("{}", format!("item {item}"));
        log::debug!("{}", format!("item {item}"));
        tracing::info!("item {item}");
        custom::info!("{}", format!("item {item}"));
        let delayed = || { tracing::info!("{}", format!("item {item}")); };
    }
    tracing::info!("{}", format!("outside loop"));
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/api.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-STRINGLY-TYPED-API",
            &["match mode { // finite dispatch candidate"][..],
        ),
        (
            "P-RUST-ASYNC-MUTEX-OVERUSE",
            &[
                "state.lock().await.len() // short lock candidate",
                "tokio::sync::Mutex::lock(state).await.is_empty()",
            ][..],
        ),
        (
            "P-RUST-BOOLEAN-PARAMETER-TRAP",
            &["execute(true, false);", "config.set(false, true);"][..],
        ),
        ("P-RUST-ERROR-TYPE-ERASURE", &["let erased ="][..]),
        (
            "P-RUST-ALLOCATING-TELEMETRY-HOTPATH",
            &[
                "tracing::info!(\"{}\", format!(\"item {item}\"));",
                "log::debug!(\"{}\", format!(\"item {item}\"));",
            ][..],
        ),
        ("P-RUST-UNNECESSARY-CLONE", &[][..]),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn generic_bound_index_preserves_declared_type_parameter_identity() {
    let mut source = String::from("fn many<r#type: Send, const N: usize, ");
    for index in 0..1_024 {
        source.push_str(&format!("T{index}, "));
    }
    source.push_str(">() where\n");
    for index in 0..1_024 {
        source.push_str(&format!("T{index}: Sync,\n"));
    }
    source.push_str(
        r#"
        T1023: Sync, // expected
        r#type: Send, // expected
        N: Send + Send,
        Foreign: Send + Send,
        T0::Assoc: Send + Send,
        for<'a> T0: Send + Send,
    {}
"#,
    );
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("// expected"))
        .map(|(index, _)| index + 1)
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/constraints.rs"), &source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-OVERGENERALIZED-GENERICS")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn ast_rust_engineering_reviews_duplicate_bounds_and_identity_wrappers() {
    let source = r#"
fn duplicates<T: Send + Send, U: Clone>(value: T, other: U)
where
    T: Send + Sync,
    U: Clone,
{}
fn lifetimes<T: 'static + 'static>(value: T) {}
fn optional<T: ?Sized>(value: &T) where T: Sized {}
fn different<T: Send + Sync, U: Send>(value: T, other: U) {}
fn associated<T: Iterator<Item = u8>>(value: T) where T: Iterator<Item = u8> {}
fn qualified<T: std::marker::Send + core::marker::Send>(value: T) {}
fn wrappers() {
    let owned = std::borrow::Cow::<str>::Owned(String::new()).into_owned();
    let borrowed = std::borrow::Cow::Borrowed("text").into_owned();
    let custom = custom::Cow::Owned(value).into_owned();
    let cell = std::cell::RefCell::new(value).into_inner();
    let ufcs = core::cell::RefCell::into_inner(RefCell::new(value));
    let shared = RefCell::new(value);
    shared.borrow();
    let extracted = shared.into_inner();
    let custom_cell = custom::RefCell::new(value).into_inner();
    let pinned = std::pin::Pin::into_inner(core::pin::Pin::new(pointer));
    let used = Pin::new(pointer);
    let extracted = Pin::into_inner(used);
    let unsafe_pin = Pin::into_inner_unchecked(Pin::new_unchecked(pointer));
    let same = u64::from(1u64);
    let same_bool = core::primitive::bool::from(true);
    let widened = u64::from(1u32);
    let inferred = u64::from(value);
    let custom_from = custom::u64::from(1u64);
    let clone = &value.clone::<u32>();
}
#[cfg(test)]
fn excluded<T: Send + Send>() { let c = RefCell::new(1).into_inner(); }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/wrappers.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-OVERGENERALIZED-GENERICS",
            &[
                "fn duplicates",
                "T: Send + Sync,",
                "U: Clone,",
                "fn lifetimes",
            ][..],
        ),
        ("P-RUST-REDUNDANT-COW", &["let owned ="][..]),
        (
            "P-RUST-REDUNDANT-REFCELL",
            &["let cell =", "let ufcs ="][..],
        ),
        ("P-RUST-REDUNDANT-PIN", &["let pinned ="][..]),
        (
            "P-RUST-IDENTITY-CONVERSION",
            &["let same =", "let same_bool ="][..],
        ),
        ("P-RUST-UNNECESSARY-CLONE", &[][..]),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_concurrency_and_resource_bounds() {
    let source = r#"
fn channels() {
    let unbounded = tokio::sync::mpsc::unbounded_channel::<u8>();
    let standard = std::sync::mpsc::channel::<u8>();
    let futures = futures::channel::mpsc::unbounded::<u8>();
    let bounded = tokio::sync::mpsc::channel::<u8>(32);
    let sync = std::sync::mpsc::sync_channel::<u8>(32);
    let custom = custom::unbounded_channel::<u8>();
    let recovered = std::sync::Mutex::lock(&state).unwrap_or_else(std::sync::PoisonError::into_inner);
    let repaired = std::sync::Mutex::lock(&state).unwrap_or_else(|error| repair(error.into_inner()));
    let unrelated = custom::Mutex::lock(&state).unwrap_or_else(PoisonError::into_inner);
}
fn resources() {
    let once = tokio::runtime::Runtime::new();
    for item in items {
        let runtime = tokio::runtime::Runtime::new();
        let thread = std::thread::spawn(move || work(item));
        let delayed = || { let later = tokio::runtime::Runtime::new(); };
        let fake = custom::thread::spawn(|| {});
    }
    for item in { let once = tokio::runtime::Runtime::new(); items } {}
    loop { match attempt() { Ok(_) => break, Err(_) => continue } } // retry
    loop { match attempt() { Ok(_) => break, Err(_) if retryable() => continue } }
    loop { match attempt() { Ok(_) => break, Err(_) => { delay(); continue; } } }
    for _ in 0..3 { match attempt() { Ok(_) => break, Err(_) => continue } }
}
async fn waiting() {
    while pending() {} // busy
    while pending() { core::hint::spin_loop(); } // busy
    loop { std::hint::spin_loop(); } // busy
    while pending() { notify().await; }
    while pending().await {}
    while ready!() {}
    let delayed = || { while pending() {} };
    #[cfg(test)]
    while pending() {}
}
fn synchronous() { while pending() { std::hint::spin_loop(); } }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/concurrency.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-UNBOUNDED-CHANNEL",
            &["let unbounded =", "let standard =", "let futures ="][..],
        ),
        ("P-RUST-POISON-RECOVERY", &["let recovered ="][..]),
        ("P-RUST-RUNTIME-CREATION-IN-LOOP", &["let runtime ="][..]),
        ("P-RUST-THREAD-SPAWN-IN-LOOP", &["let thread ="][..]),
        (
            "P-RUST-RETRY-WITHOUT-BOUND",
            &["loop { match attempt() { Ok(_) => break, Err(_) => continue } } // retry"][..],
        ),
        (
            "P-RUST-ASYNC-BUSY-WAIT",
            &[
                "while pending() {} // busy",
                "while pending() { core::hint::spin_loop(); } // busy",
                "loop { std::hint::spin_loop(); } // busy",
            ][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_drop_cancellation_and_io_failure() {
    let source = r#"
impl std::ops::Drop for Resource {
    fn drop(&mut self) {
        std::thread::sleep(duration);
        std::fs::write(path, data);
        futures::executor::block_on(close());
        assert!(ready);
        std::panic::panic_any(error);
        let delayed = || { std::thread::sleep(duration); panic!("later"); };
        fn nested() { std::thread::sleep(duration); panic!("later"); }
        let future = async { std::thread::sleep(duration); };
        custom::sleep(duration);
        custom::panic!("custom");
        #[cfg(test)]
        std::thread::sleep(test_duration);
        #[cfg(test)]
        panic!("test only");
    }
}
impl custom::Drop for Other {
    fn drop(&mut self) { std::thread::sleep(duration); panic!("custom trait"); }
}
fn normal() { std::thread::sleep(duration); panic!("not a destructor"); }
#[cfg(test)]
impl Drop for Fixture {
    fn drop(&mut self) { std::thread::sleep(duration); panic!("fixture"); }
}
async fn jobs() {
    tokio::time::timeout(duration, tokio::task::spawn_blocking(work)).await;
    tokio::task::spawn_blocking(work).abort();
    tokio::time::timeout_at(deadline, tokio::runtime::Handle::spawn_blocking(&handle, work)).await;
    let mut handle = tokio::task::spawn_blocking(work);
    tokio::time::timeout(duration, &mut handle).await;
    tokio::time::timeout(duration, tokio::spawn(future)).await;
    custom::timeout(duration, tokio::task::spawn_blocking(work)).await;
}
fn fallbacks() {
    let absent = std::fs::read_to_string(path).ok();
    let ignored = std::fs::File::open(path).ok();
    let kept = std::fs::read_to_string(path)?;
    let custom = custom::fs::read(path).ok();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/lifecycle.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-DROP-BLOCKING",
            &[
                "std::thread::sleep(duration);",
                "std::fs::write(path, data);",
                "futures::executor::block_on(close());",
            ][..],
        ),
        (
            "P-RUST-DROP-PANIC",
            &["assert!(ready);", "std::panic::panic_any(error);"][..],
        ),
        (
            "P-RUST-BLOCKING-TASK-CANCELLATION",
            &[
                "tokio::time::timeout(duration, tokio::task::spawn_blocking",
                "tokio::task::spawn_blocking(work).abort()",
                "tokio::time::timeout_at(deadline, tokio::runtime::Handle::spawn_blocking",
            ][..],
        ),
        (
            "P-RUST-IO-ERROR-DISCARDED",
            &["let absent =", "let ignored ="][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn char_count_for_limit_only_reports_unbounded_strict_maximum_checks() {
    let source = r#"
fn checks(text: &str, limit: usize) {
    let report_maximum = text.chars().count() > 512;
    let report_reverse = 0x40_usize < (text.trim().chars().count());
    let bounded = text.chars().take(513).count() > 512;
    let exact = text.chars().count();
    let equal = text.chars().count() == 512;
    let report_named = text.chars().count() > limit;
    let report_named_reverse = (limit) < text.chars().count();
    let report_module_constant = text.chars().count() > crate::limits::MAX_LENGTH;
    let computed = text.chars().count() > limit();
    let cast = text.chars().count() > (settings.max as usize);
    let field = text.chars().count() > settings.max;
    let associated = text.chars().count() > usize::MAX;
    let named_bounded = text.chars().take(limit).count() > limit;
    let named_minimum = text.chars().count() < limit;
    let bytes = text.bytes().count() > 512;
    let zero = text.chars().count() > 0;
    let filter = text.chars().filter(char::is_ascii).count() > 512;
    let minimum = text.chars().count() < 512;
    let already_bounded = text.chars().nth(512).is_some();
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/limits.rs"), source);
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("let report_").then_some(index + 1))
        .collect();
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-CHAR-COUNT-FOR-LIMIT")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn whitespace_adapters_only_match_locally_redundant_operations() {
    let source = r#"
fn run(value: &str, other: &str) {
    let report_empty = value.split_whitespace().filter(|token| !token.is_empty());
    let report_ascii = value.split_ascii_whitespace().filter(|token| (!token.is_empty()));
    let report_trim = value.split_whitespace().map(str::trim).filter(|token| !token.is_empty());
    let report_qualified = value.split_whitespace()
        .map(core::primitive::str::trim); // report adapter
    let delimiter = value.split(',').filter(|token| !token.is_empty());
    let delimiter_trim = value.split(',').map(str::trim);
    let ascii_trim = value.split_ascii_whitespace().map(str::trim);
    let transformed = value.split_whitespace().map(custom_trim).filter(|token| !token.is_empty());
    let captured = value.split_whitespace().filter(|_| !other.is_empty());
    let length = value.split_whitespace().filter(|token| token.len() > 2);
    let keep_empty = value.split_whitespace().filter(|token| token.is_empty());
    let effects = value.split_whitespace().filter(|token| { record(token); !token.is_empty() });
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/whitespace.rs"), source);
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            (line.contains("let report_empty")
                || line.contains("let report_ascii")
                || line.contains("let report_trim")
                || line.contains("// report adapter"))
            .then_some(index + 1)
        })
        .collect();
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-REDUNDANT-WHITESPACE-ADAPTER")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn literal_replace_chain_reports_once_at_first_replacement_and_avoids_clippy_overlap() {
    let source = r#"
fn run(value: &str, dynamic: &str) {
    let long = value
        .replace("first", "second") // report chain
        .replace("second", "third")
        .replace("accent", "é")
        .replace("other", "last")
        .replace("yet", "else");
    let short = value.replace("a", "1").replace("b", "2").replace("c", "3");
    let shared_output = value
        .replace("a", "1").replace("b", "2").replace("c", "3").replace("d", "4")
        .replace("e", "4");
    let dynamic_pattern = value.replace("a", "1").replace("b", "2").replace(dynamic, "3").replace("d", "4");
    let dynamic_output = value.replace("a", "1").replace("b", "2").replace("c", dynamic).replace("d", "4");
    let characters = value.replace('a', "1").replace('b', "2").replace('c', "3").replace('d', "4");
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let findings = rustok_doctor::scan_source(Path::new("src/replacement.rs"), source);
    let at = source
        .lines()
        .position(|line| line.contains("// report chain"))
        .unwrap()
        + 1;
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-LITERAL-REPLACE-CHAIN")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, [at]);
}

#[test]
fn filter_normalization_reports_captured_text_not_row_values_or_hoisted_terms() {
    let source = r#"
struct Row { name: String, alias: Option<String> }

fn search(rows: &[Row], query: Option<&str>) {
    let _ = rows.iter().filter(|row| {
        if let Some(q) = query {
            let term = q.trim().to_lowercase(); // report here
            return row.name.to_lowercase().contains(&term);
        }
        true
    });
    let _ = rows.iter().filter(|row| {
        if let Some(query) = query {
            let term = query.trim()
                .to_ascii_lowercase(); // report here
            return row.name.to_ascii_lowercase().contains(&term);
        }
        true
    });
    let normalized = query.map(|q| q.trim().to_lowercase());
    let _ = rows.iter().filter(|row| {
        if let Some(ref term) = normalized {
            return row.name.to_lowercase().contains(term);
        }
        true
    });
    let _ = rows.iter().filter(|row| {
        if let Some(q) = &row.alias {
            let term = q.trim().to_lowercase();
            return row.name.to_lowercase().contains(&term);
        }
        true
    });
    let _ = rows.iter().filter(|row| {
        if let Some(q) = query {
            let term = row.name.trim().to_lowercase();
            return term.contains(q);
        }
        true
    });
    let options = [Some(" test "), None];
    let _ = options.iter().filter(|row| {
        if let Some(value) = row {
            let term = value.trim().to_lowercase();
            return !term.is_empty();
        }
        true
    });
    let _ = rows.iter().filter(|row| {
        if let Some(q) = query {
            if row.name.is_empty() {
                return false;
            }
            let term = q.trim().to_lowercase();
            return row.name.to_lowercase().contains(&term);
        }
        true
    });
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report here").then_some(index + 1))
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/search.rs"), source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-REPEATED-FILTER-NORMALIZATION")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn json_clone_for_status_reviews_only_direct_serde_checks_on_stable_places() {
    let source = r#"
fn inspect(entry: &serde_json::Value, job: &Job) {
    let _ = serde_json::from_value::<Binding>(entry.clone()).is_ok(); // report here
    let entry = &entry;
    let _ = serde_json::from_value::<Binding>((*entry).clone()).is_ok(); // report here
    let _ = ::serde_json::from_value::<Binding>(
        job.input_payload.clone(), // report here
    ).is_err();
    let _ = serde_json::from_value::<Binding>(entry.clone())?;
    let _ = serde_json::from_value::<Binding>(job.input_payload).is_ok();
    let _ = other_json::from_value::<Binding>(entry.clone()).is_ok();
    let _ = from_value::<Binding>(entry.clone()).is_ok();
    let _ = serde_json::from_value::<Binding>(make_value().clone()).is_ok();
    let _ = serde_json::from_value::<Binding>(entry["nested"].clone()).is_ok();
    let _ = serde_json::from_value::<Binding>(entry.clone()).map(identity).is_ok();
    let _ = Binding::deserialize(entry).is_ok();
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report here").then_some(index + 1))
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/json_input.rs"), source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-JSON-CLONE-FOR-STATUS")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn borrowed_json_decode_and_shape_filter_review_only_bounded_shapes() {
    let source = r#"
fn from_json<T>(value: &serde_json::Value) -> Result<T, Error> {
    serde_json::from_value(value.clone()).map_err(convert) // borrowed decode
}
fn read_settings(value: &serde_json::Value, model: &Model) {
    let _ = serde_json::from_value::<Record>(value.clone()).ok(); // borrowed decode
    let _ = ::serde_json::from_value::<Record>(model.payload.clone()).map_err(convert); // borrowed decode
    let _ = serde_json::from_value::<Record>((*value).clone()).ok(); // borrowed decode
    let _ = serde_json::from_value::<Record>(value.clone()).is_ok(); // status only
    let _ = serde_json::from_value::<Record>(model.payload).map_err(convert);
    let _ = serde_json::from_value::<Record>(make().clone()).map_err(convert);
    let _ = serde_json::from_value::<Record>(value["data"].clone()).ok();
    let _ = another::from_value::<Record>(value.clone()).map_err(convert);
    let _ = serde_json::from_value::<Record>(value.clone()).map(convert);
    let _ = Record::deserialize(value).map_err(convert);
}
fn metadata(existing: Option<&serde_json::Value>) {
    let mut data = existing.cloned() // shape filter
        .filter(|value| value.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    data = adjust(data);
}
fn array(existing: std::option::Option<&serde_json::Value>) {
    let data = existing.cloned().filter(|value| value.is_array()); // shape filter
}
fn already_filtered(existing: Option<&serde_json::Value>) {
    let data = existing.filter(|value| value.is_object()).cloned();
}
fn cheap_null_rejection(existing: Option<&serde_json::Value>) {
    let data = existing.cloned().filter(|value| !value.is_null());
}
fn unknown_type(existing: Option<&custom::Value>) {
    let data = existing.cloned().filter(|value| value.is_object());
}
fn unknown_predicate(existing: Option<&serde_json::Value>) {
    let data = existing.cloned().filter(|value| inspect(value));
}
fn shadowed(existing: Option<&serde_json::Value>) {
    let existing = other();
    let data = existing.cloned().filter(|value| value.is_object());
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/json_input.rs"), source);
    for (rule, marker) in [
        ("P-RUST-ZERO-COPY-OPPORTUNITY", "// borrowed decode"),
        ("P-RUST-CLONE-BEFORE-FILTER", "// shape filter"),
        ("P-RUST-JSON-CLONE-FOR-STATUS", "// status only"),
    ] {
        let expected: Vec<_> = source
            .lines()
            .enumerate()
            .filter_map(|(index, line)| line.contains(marker).then_some(index + 1))
            .collect();
        let actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        assert_eq!(actual, expected, "{rule}");
    }
}

#[test]
fn json_copy_projection_reviews_selected_decode_and_collected_arrays() {
    let source = r#"
fn run(payload: &serde_json::Value, other: &serde_json::Value, row: QueryResult, raw: &str) {
    let patch = serde_json::from_value::<Patch>(
        payload.get("patch").cloned().unwrap_or_else(|| payload.clone()), // selected
    ).map_err(convert)?;
    let stroke_value = payload.get("stroke").cloned().unwrap_or_else(|| payload.clone()); // selected
    let stroke = serde_json::from_value::<KeyStroke>(stroke_value).map_err(convert)?;
    let other_value = payload.get("stroke").cloned().unwrap_or_else(|| other.clone());
    let stroke = serde_json::from_value::<KeyStroke>(other_value).map_err(convert)?;
    let unbound = payload.get("stroke").cloned().unwrap_or_else(|| payload.clone());
    inspect(&unbound);
    let stroke = serde_json::from_value::<KeyStroke>(unbound).map_err(convert)?;
    let wrong_key = serde_json::from_value::<Patch>(payload.get(key).cloned().unwrap_or_else(|| payload.clone())).map_err(convert)?;
    let borrowed = Patch::deserialize(payload.get("patch").unwrap_or(payload)).map_err(convert)?;
    let values: Vec<_> = row.try_get::<serde_json::Value>("", "synonyms").map_err(convert)?
        .as_array().cloned().unwrap_or_default().into_iter() // array copy
        .filter_map(|value| value.as_str().map(ToOwned::to_owned)).collect();
    let warnings: Vec<_> = serde_json::from_str::<serde_json::Value>(raw).ok()
        .and_then(|value| value.as_array().cloned()) // array copy
        .unwrap_or_default().into_iter()
        .filter_map(|value| value.as_str().map(ToString::to_string)).collect();
    let translations: Vec<_> = payload.get("translations").and_then(Value::as_array)
        .cloned().unwrap_or_default().into_iter() // array copy
        .filter_map(|value| match serde_json::from_value::<Translation>(value) {
            Ok(item) => Some(item), Err(err) => { warn(err); None }
        }).collect();
    let lazy = row.try_get::<serde_json::Value>("", "synonyms").map_err(convert)?
        .as_array().cloned().unwrap_or_default().into_iter()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned));
    let unknown: Vec<_> = other.as_array().cloned().unwrap_or_default().into_iter()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned)).collect();
    let borrowed: Vec<_> = payload.get("translations").and_then(Value::as_array)
        .into_iter().flatten().filter_map(|value| Translation::deserialize(value).ok()).collect();
    let arbitrary: Vec<_> = payload.get("translations").and_then(Value::as_array)
        .cloned().unwrap_or_default().into_iter().filter_map(|value| opaque(value)).collect();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/json_projection.rs"), source);
    for (rule, marker) in [
        ("P-RUST-ZERO-COPY-OPPORTUNITY", "// selected"),
        ("P-RUST-INTERMEDIATE-COLLECT", "// array copy"),
    ] {
        let expected: Vec<_> = source
            .lines()
            .enumerate()
            .filter_map(|(index, line)| line.contains(marker).then_some(index + 1))
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected, "{rule}");
    }
}

#[test]
fn file_local_sort_key_helpers_and_optional_position_maps_keep_boundaries() {
    let source = r#"
fn entry_sort_key(entry: &Entry) -> (Id, String, String) {
    (entry.id, entry.account_code.as_str().to_string(), entry.direction.as_str().to_string())
}
fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by_key(entry_sort_key); // sort helper
}
impl Owner {
    fn links(&self, links: &mut [Link]) {
        links.sort_by_key(|link| entry_sort_key(&link.entry)); // sort helper
    }
}
fn cached(entries: &mut [Entry]) {
    entries.sort_by_cached_key(entry_sort_key);
}
fn shadowed(entries: &mut [Entry], entry_sort_key: fn(&Entry) -> Id) {
    entries.sort_by_key(entry_sort_key);
}
fn local_shadow(entries: &mut [Entry]) {
    let entry_sort_key = other_key;
    entries.sort_by_key(entry_sort_key);
}
fn closure_shadow(entries: &mut [Entry]) {
    entries.sort_by_key(|entry_sort_key| entry_sort_key(&entry_sort_key.entry));
}
fn computed(entries: &mut [Entry]) {
    entries.sort_by_key(|entry| entry_sort_key(&convert(entry)));
}
fn variant(entries: &mut [Entry]) {
    entries.sort_by_key(later_item);
    fn later_item(entry: &Entry) -> Id { entry.id }
}
mod nested {
    fn variant(entries: &mut [Entry]) { entries.sort_by_key(entry_sort_key); }
}
fn cheap(entry: &Entry) -> Id { entry.id }
fn no_allocation(entries: &mut [Entry]) {
    entries.sort_by_key(cheap);
}
fn lookup(cart: &Cart) {
    cart.adjustments.iter().map(|adjustment| Output {
        line_item_index: adjustment.line_item_id.and_then(|line_item_id| {
            cart.line_items.iter().position(|item| item.id == line_item_id) // optional position
        }),
        metadata: adjustment.metadata.clone(),
    }).collect::<Vec<_>>();
    cart.tax_lines.iter().map(|line| Output {
        line_item_index: line.line_item_id.and_then(|id| cart.line_items.iter().position(|item| id == item.id)), // optional position
    }).collect::<Vec<_>>();
    cart.tax_lines.iter().map(|line| Output {
        line_item_index: line.line_item_id.and_then(|id| line.items.iter().position(|item| item.id == id)),
    }).collect::<Vec<_>>();
    cart.tax_lines.iter().map(|line| Output {
        line_item_index: other.line_item_id.and_then(|id| cart.line_items.iter().position(|item| item.id == id)),
    }).collect::<Vec<_>>();
    cart.tax_lines.iter().map(|line| Output {
        metadata: mutate(&mut cart),
        line_item_index: line.line_item_id.and_then(|id| cart.line_items.iter().position(|item| item.id == id)),
    }).collect::<Vec<_>>();
    cart.tax_lines.iter().map(|line| Output {
        line_item_index: line.line_item_id.and_then(|id| index.get(&id).copied()),
    }).collect::<Vec<_>>();
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/order.rs"), source);
    for (rule, marker) in [
        ("P-RUST-ALLOCATING-SORT-KEY", "// sort helper"),
        ("P-RUST-REPEATED-LINEAR-LOOKUP", "// optional position"),
    ] {
        let expected: Vec<_> = source
            .lines()
            .enumerate()
            .filter_map(|(index, line)| line.contains(marker).then_some(index + 1))
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected, "{rule}");
    }
}

#[test]
fn sort_key_and_position_replay_preserves_tie_order_and_missing_keys() {
    // The labels are the real Marketplace enum as_str() labels, and
    // numeric IDs replicate the ordered identity components.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Entry {
        order_line_item_id: u128,
        assessment_id: u128,
        account_code: &'static str,
        direction: &'static str,
        serial: usize,
    }
    fn owned(entry: &Entry) -> (u128, u128, String, String) {
        (
            entry.order_line_item_id,
            entry.assessment_id,
            entry.account_code.to_string(),
            entry.direction.to_string(),
        )
    }
    fn borrowed(entry: &Entry) -> (u128, u128, &str, &str) {
        (
            entry.order_line_item_id,
            entry.assessment_id,
            entry.account_code,
            entry.direction,
        )
    }
    let entries: Vec<_> = (0..300)
        .map(|i| Entry {
            order_line_item_id: (i % 7) as u128,
            assessment_id: (i % 5) as u128,
            account_code: [
                "seller_payable",
                "marketplace_clearing",
                "platform_commission_revenue",
            ][i % 3],
            direction: ["debit", "credit"][i % 2],
            serial: i,
        })
        .rev()
        .collect();
    let mut old = entries.clone();
    old.sort_by_key(owned);
    let mut cached = entries.clone();
    cached.sort_by_cached_key(owned);
    let mut direct = entries;
    direct.sort_by(|a, b| borrowed(a).cmp(&borrowed(b)));
    assert_eq!(old, cached);
    assert_eq!(old, direct);
    // Checkout inputs may be absent, missing, or duplicated. The index
    // must keep the FIRST match, never overwrite a previous position.
    let rows = [5_u128, 1, 5, 9, 1];
    let inputs = [Some(5), None, Some(9), Some(42), Some(1), Some(5)];
    let old: Vec<_> = inputs
        .iter()
        .map(|input| input.and_then(|id| rows.iter().position(|row| *row == id)))
        .collect();
    let mut index = std::collections::HashMap::new();
    for (position, key) in rows.iter().copied().enumerate() {
        index.entry(key).or_insert(position);
    }
    let new: Vec<_> = inputs
        .iter()
        .map(|input| input.and_then(|id| index.get(&id).copied()))
        .collect();
    assert_eq!(old, new);
    assert_eq!(new, [Some(0), None, Some(3), None, Some(1), Some(0)]);
}

#[test]
fn repeated_linear_lookup_reviews_leading_for_loop_searches() {
    let source = r#"
fn review() {
    for name in names {
        let first = reference.tables.iter().find(|row| row.relation == name); // report here
        let second = candidate.tables.iter().find(|row| row.relation == name); // report here
        compare(first, second);
    }
    for field in &fields {
        if !seen.insert(field.key.as_str()) { return Err(duplicate()); }
        let source = snapshot.fields.iter().find(|source| source.descriptor.key == field.key).ok_or(missing())?; // report here
        apply(source);
    }
    for owner in owners {
        let first = old.iter().find(|row| row.topic() == owner.topic() && row.group_name() == owner.predecessor_group()).ok_or_else(missing)?; // report here
        let second = released.iter().find(|row| { row.topic() == owner.topic() && row.group_name() == owner.successor_group() }).ok_or_else(missing)?; // report here
        let third = current.iter().find(|row| row.topic() == owner.topic() && row.group_name() == owner.successor_group()).ok_or_else(missing)?; // report here
        verify(first, second, third);
    }
    for route in routes.iter() {
        let locale = target_routes.iter().find(|target| target.locale == route.locale).map(|r| r.locale.as_str()).or(fallback).unwrap_or(first); // report here
        send(locale);
    }
    for item in items.iter().take(1) {
        let selected = rows.iter().find(|row| row.id == item.id);
        use_it(selected);
    }
    for item in items {
        let selected = item.rows.iter().find(|row| row.id == item.id);
        use_it(selected);
    }
    for item in items {
        let selected = rows.iter().find(|row| row.id == fixed);
        use_it(selected);
    }
    for item in items {
        let selected = rows.iter().find(|row| row.id == item.id || row.other == item.other);
        use_it(selected);
    }
    for item in items {
        let selected = rows.iter().find(|row| row.key(extra) == item.key(extra));
        use_it(selected);
    }
    for item in items {
        let selected = rows.iter().find(|row| row.id == item.id); // report here
        let nested = selected.iter().find(|row| row.id == item.id);
        use_it(nested);
    }
    for item in items {
        observe();
        let selected = rows.iter().find(|row| row.id == item.id);
        use_it(selected);
    }
    for item in items {
        let selected = index.get(&item.id);
        use_it(selected);
    }
}
#[cfg(test)]
fn fixture() {
    for item in items { let selected = rows.iter().find(|row| row.id == item.id); }
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report here").then_some(index + 1))
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/for_lookup.rs"), source)
        .into_iter()
        .filter(|f| f.pattern_id == "P-RUST-REPEATED-LINEAR-LOOKUP")
        .map(|f| f.line)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn repeated_linear_lookup_reviews_filter_membership_by_outer_key() {
    let source = r#"
fn inspect() {
    let remaining = providers.iter().filter(|provider| {
        !candidates.iter().any(|candidate| candidate.id == provider.id) // report here
            && provider_allowed(provider)
    });
    let missing = request.permissions.iter().filter(|permission| {
        !matched_permissions.iter().any(|matched| matched == *permission) // report here
    });
    let unknown = object.keys().filter(|candidate| !allowed_keys.iter().any(|allowed| allowed == *candidate)); // report here
    let matches = rows.into_iter().filter(|row| reference.iter().any(|entry| row.id == entry.id)); // report here
    let indexed = rows.iter().filter(|row| index.contains(&row.id));
    let singleton = maybe_row.filter(|row| reference.iter().any(|entry| row.id == entry.id));
    let own_collection = rows.iter().filter(|row| row.entries.iter().any(|entry| row.id == entry.id));
    let same_collection = rows.iter().filter(|row| rows.iter().any(|entry| row.id == entry.id));
    let fixed = rows.iter().filter(|row| reference.iter().any(|entry| entry.id == fixed));
    let other_key = rows.iter().filter(|row| reference.iter().any(|entry| row.id == entry.other()));
    let side_effect = rows.iter().filter(|row| { observe(); reference.iter().any(|entry| row.id == entry.id) });
    let alternative = rows.iter().filter(|row| reference.iter().any(|entry| row.id == entry.id) || enabled(row));
    let scalar_clippy = rows.iter().filter(|row| reference.iter().any(|entry| entry == row));
    let captured_shadow = rows.iter().filter(|reference| reference.iter().any(|entry| entry.id == reference.id));
}
#[cfg(test)]
fn fixture() {
    let remaining = providers.iter().filter(|provider| candidates.iter().any(|candidate| candidate.id == provider.id));
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report here").then_some(index + 1))
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/filter_lookup.rs"), source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-REPEATED-LINEAR-LOOKUP")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn repeated_linear_lookup_reports_inner_search_by_outer_key() {
    let source = r#"
fn sample(rows: &[Row], keys: &[Item], owned: Vec<Item>, fixed: &str) {
    let _ = keys.iter().map(|key| {
        let selected = rows.iter().find(|row| row.id == key.id); // report here
        selected
    });
    let _ = owned.into_iter().filter_map(|key| {
        let selected = rows.iter()
            .find(|row| key.id == row.id) // report here
            .cloned()?;
        Some(selected)
    });
    let _ = keys.iter().map(|key| {
        let selected = rows.iter().find(|row| &row.id == key); // report here
        selected.ok_or_else(failure)
    });
    let _ = keys.iter().map(|key| {
        let selected = rows.iter().find(|row| row.id == fixed);
        selected
    });
    let _ = keys.iter().map(|key| {
        let selected = key.rows.iter().find(|row| row.id == key.id);
        selected
    });
    let _ = keys.iter().map(|key| {
        let selected = index.get(&key.id);
        selected
    });
    let _ = keys.iter().map(|key| {
        let selected = rows.iter().find(|row| row.id == key.id && row.active);
        selected
    });
    let _ = keys.iter().map(|key| {
        let rows = key.rows();
        let selected = rows.iter().find(|row| row.id == key.id);
        selected
    });
    let _ = maybe_key.map(|key| {
        let selected = rows.iter().find(|row| row.id == key.id);
        selected
    });
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report here").then_some(index + 1))
        .collect();
    let actual: Vec<_> = rustok_doctor::scan_source(Path::new("src/lookup.rs"), source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-REPEATED-LINEAR-LOOKUP")
        .map(|finding| {
            assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
            assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
            finding.line
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn ast_rust_engineering_reviews_iterator_and_conversion_candidates() {
    let source = r#"
fn iterators() {
    let early = items.iter().cloned().filter(|value| keep(value));
    let late = items.iter().filter(|value| keep(value)).cloned();
    let copied = items.iter().copied().filter(|value| keep(value));
    let exists = items.iter().filter(|value| keep(value)).count() > 0;
    let empty = 0 == items.iter().count();
    let exact = items.iter().count() > 4;
    let unsupported = custom.count() == 0;
    let chain = a.iter().chain(b.iter().collect::<Vec<_>>());
    let zip = a.iter().zip(b.iter().collect::<std::vec::Vec<_>>());
    let custom = b.iter().collect::<custom::Vec<_>>().into_iter();
    let ordinary = a.iter().chain(b.iter());
    values.sort();
    values.sort(); // repeat
    other.sort();
    values.sort();
    values.sort_unstable();
}
fn minimum() -> Option<u32> {
    let mut values: Vec<u32> = load();
    values.sort(); // endpoint
    values.into_iter().next()
}
fn maximum() -> Option<u32> {
    let mut values: std::vec::Vec<u32> = load();
    values.sort_unstable(); // endpoint
    values.into_iter().next_back()
}
fn retained() {
    let mut values: Vec<u32> = load();
    values.sort();
    inspect(&values);
    values.into_iter().next();
}
fn conversions() {
    let value = serde_json::from_value(serde_json::to_value(source)?);
    let text = serde_json::from_str(&serde_json::to_string(source)?);
    let bytes = serde_json::from_slice(&serde_json::to_vec(source)?);
    let custom = custom::from_value(serde_json::to_value(source)?);
    let separate = serde_json::from_value(value);
    for part in parts {
        result = format!("{}{}", result, part); // rebuild
        result = format!("{}{}", other, part);
        result.push_str(part);
        let delayed = || { result = format!("{}{}", result, part); };
    }
    result = format!("{}{}", result, part);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/iterators.rs"), source);
    for (rule, expected) in [
        ("P-RUST-CLONE-BEFORE-FILTER", &[][..]),
        (
            "P-RUST-COUNT-FOR-EXISTENCE",
            &["let exists =", "let empty ="][..],
        ),
        (
            "P-RUST-INTERMEDIATE-COLLECT",
            &["let chain =", "let zip ="][..],
        ),
        ("P-RUST-REPEATED-SORT", &["values.sort(); // repeat"][..]),
        (
            "P-RUST-SORT-FOR-EXTREMUM",
            &[
                "values.sort(); // endpoint",
                "values.sort_unstable(); // endpoint",
            ][..],
        ),
        (
            "P-RUST-JSON-ROUND-TRIP",
            &[
                "let value = serde_json::from_value",
                "let text = serde_json::from_str",
                "let bytes = serde_json::from_slice",
            ][..],
        ),
        (
            "P-RUST-STRING-REBUILD-IN-LOOP",
            &["result = format!(\"{}{}\", result, part); // rebuild"][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_raw_ownership_and_initialization() {
    let source = r#"
fn ownership() {
    Box::into_raw(value); // discarded
    let _ = std::sync::Arc::into_raw(shared);
    let retained = Box::into_raw(value);
    custom::Box::into_raw(value);
    std::mem::forget(Box::new(value));
    core::mem::forget(std::rc::Rc::new(value));
    custom::forget(Box::new(value));
    std::mem::forget(existing);
    let value = std::mem::ManuallyDrop::into_inner(core::mem::ManuallyDrop::new(value));
    let manual = ManuallyDrop::new(value);
    let retained = ManuallyDrop::into_inner(manual);
    let custom = custom::ManuallyDrop::into_inner(ManuallyDrop::new(value));
    let recovered = unsafe { Box::from_raw(alloc::boxed::Box::into_raw(value)) };
    let reconstructed = unsafe { Arc::from_raw(retained) };
    let other = unsafe { custom::Box::from_raw(Box::into_raw(value)) };
}
fn memory() {
    let mut bytes = [0u8; 128];
    bytes.fill(0); // duplicate
    let mut needed = [0u8; 128];
    use_buffer(&mut needed);
    needed.fill(0);
    let mut nonzero = [1u8; 128];
    nonzero.fill(0);
    let mut unknown = [0u8; LENGTH];
    unknown.fill(0);
    let immediate = unsafe { std::mem::MaybeUninit::<u32>::uninit().assume_init() };
    let direct = unsafe { core::mem::MaybeUninit::assume_init(MaybeUninit::<u32>::uninit()) };
    let initialized = unsafe { MaybeUninit::new(42u32).assume_init() };
    let literal = unsafe { 42u32 };
    unsafe {} // empty
    unsafe { operation() };
}
#[cfg(test)]
fn fixture() { Box::into_raw(value); }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/raw_memory.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-DISCARDED-RAW-OWNER",
            &[
                "Box::into_raw(value); // discarded",
                "let _ = std::sync::Arc::into_raw",
            ][..],
        ),
        (
            "P-RUST-FORGOTTEN-FRESH-OWNER",
            &[
                "std::mem::forget(Box::new",
                "core::mem::forget(std::rc::Rc::new",
            ][..],
        ),
        (
            "P-RUST-REDUNDANT-MANUALLYDROP",
            &["let value = std::mem::ManuallyDrop::into_inner"][..],
        ),
        ("P-RUST-RAW-OWNER-ROUND-TRIP", &["let recovered ="][..]),
        (
            "P-RUST-REDUNDANT-ZERO-FILL",
            &["bytes.fill(0); // duplicate"][..],
        ),
        (
            "P-RUST-REDUNDANT-UNSAFE-BLOCK",
            &["let literal =", "unsafe {} // empty"][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
    let immediate: Vec<_> = findings
        .iter()
        .filter(|finding| {
            finding.pattern_id == "P-RUST-MAYBEUNINIT-PROOF"
                && finding.rule_name == "Fresh Uninitialized Storage Assumed Initialized"
        })
        .map(|finding| finding.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            line.trim_start().starts_with("let immediate =")
                || line.trim_start().starts_with("let direct =")
        })
        .map(|(index, _)| index + 1)
        .collect();
    assert_eq!(immediate, expected);
}

#[test]
fn ast_rust_engineering_reviews_numeric_integrity() {
    let source = r#"
fn numbers() {
    let nan = value == f64::NAN;
    let unordered = core::f32::NAN < value;
    let correct = value.is_nan();
    let custom = value == custom::f64::NAN;
    let fraction = (3u32 / 2) as f64;
    let fraction2 = (5u8 / 2u8) as f32;
    let right_typed = (5 / 2u8) as f32;
    let mismatched = (5u16 / 2u8) as f32;
    let invalid_literal = (300 / 2u8) as f32;
    let conditional = (#[cfg(feature = "fraction")] (5u8 / 2)) as f32;
    let exact = (4u32 / 2) as f64;
    let floating = 3f64 / 2f64;
    let inferred = (3 / 2) as f64;
    let dynamic = (count / total) as f64;
    let wrapped = 255u8.wrapping_add(1);
    let clamped = 0u16.saturating_sub(1);
    let product = 200u8.saturating_mul(2);
    let huge = 340282366920938463463374607431768211455u128.wrapping_add(1);
    let fits = 5u8.wrapping_add(1);
    let intentional = counter.wrapping_add(1);
    let target_dependent = 0usize.saturating_sub(1);
    let signed = 127i8.saturating_add(1);
    let ambiguous_receiver = 255.wrapping_add(1u8);
    for _ in 10..2 {} // reversed
    for _ in 10u32..=2u32 {} // reversed
    for _ in 10..2u32 {} // right endpoint determines type
    for _ in 300..2u8 {} // invalid endpoint
    for _ in 10u16..2u8 {} // incompatible endpoints
    for _ in (2..10).rev() {}
    for _ in 2..2 {}
    for _ in start..end {}
    let layout = std::alloc::Layout::from_size_align(count * std::mem::size_of::<T>(), alignment);
    let layout2 = core::alloc::Layout::from_size_align(core::mem::size_of::<T>() * count, alignment);
    let checked = std::alloc::Layout::from_size_align(count.checked_mul(std::mem::size_of::<T>())?, alignment);
    let typed = std::alloc::Layout::array::<T>(count);
    let custom = custom::Layout::from_size_align(count * std::mem::size_of::<T>(), alignment);
    let seconds = std::time::Duration::from_secs(std::time::Duration::as_millis(&delay) as u64);
    let nanos = core::time::Duration::from_nanos(core::time::Duration::as_secs(&delay));
    let matching = std::time::Duration::from_millis(std::time::Duration::as_millis(&delay) as u64);
    let converted = std::time::Duration::from_secs((std::time::Duration::as_millis(&delay) / 1000) as u64);
    let custom = std::time::Duration::from_secs(custom::Duration::as_millis(&delay) as u64);
    text.push_str(&custom::format!("x"));
    text.push_str(&format!("x"), 1);
    text.push_str::<u8>(&format!("x"));
    text.push_str(&std::format!("x")); // real append
}
#[cfg(test)]
fn fixture() {
    let _ = value == f64::NAN;
    let _ = 255u8.wrapping_add(1);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/numeric.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-NAN-COMPARISON",
            &["let nan =", "let unordered ="][..],
        ),
        (
            "P-RUST-INTEGER-DIVISION-BEFORE-FLOAT",
            &["let fraction =", "let fraction2 =", "let right_typed ="][..],
        ),
        (
            "P-RUST-LITERAL-OVERFLOW-POLICY",
            &[
                "let wrapped =",
                "let clamped =",
                "let product =",
                "let huge =",
            ][..],
        ),
        (
            "P-RUST-REVERSED-LITERAL-RANGE",
            &[
                "for _ in 10..2 {}",
                "for _ in 10u32..=2u32",
                "for _ in 10..2u32",
            ][..],
        ),
        (
            "P-RUST-UNCHECKED-ALLOCATION-SIZE",
            &["let layout =", "let layout2 ="][..],
        ),
        (
            "P-RUST-DURATION-UNIT-MISMATCH",
            &["let seconds =", "let nanos ="][..],
        ),
        ("P-RUST-STRING-FORMAT-ALLOCATION", &[][..]),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_io_and_timer_boundaries() {
    let source = r#"
async fn io() {
    let pattern = regex::Regex::new("fixed");
    let mut interval = tokio::time::interval(period);
    for input in inputs {
        let compiled = regex::Regex::new("fixed");
        let byte_pattern = regex::bytes::Regex::new(r"fixed");
        let dynamic = regex::Regex::new(input);
        let custom = custom::Regex::new("fixed");
        let client = reqwest::Client::builder();
        let blocking_client = reqwest::blocking::Client::builder();
        std::io::Write::flush(&mut writer)?;
        tokio::io::AsyncWriteExt::flush(&mut writer).await?;
        let timer = tokio::time::interval(period);
        let timer_at = tokio::time::interval_at(start, period);
        interval.tick().await;
        let delayed = || { regex::Regex::new("later"); };
    }
    for input in { let once = regex::Regex::new("once"); inputs } {}
    let bytes = std::io::Read::bytes(std::fs::File::open(path)?);
    let bytes2 = std::fs::File::open(path)?.bytes();
    let buffered = std::io::Read::bytes(std::io::BufReader::new(std::fs::File::open(path)?));
    let memory = std::io::Read::bytes(cursor);
    let custom = custom::File::open(path)?.bytes();
    let body = reqwest::get(url).await?.bytes().await?;
    let text = reqwest::get(url).await?.text().await?;
    let json = reqwest::get(url).await?.json::<Payload>().await?;
    let stream = reqwest::get(url).await?.bytes_stream();
    let elsewhere = response.bytes().await?;
    let custom = custom::get(url).await?.bytes().await?;
    #[cfg(test)]
    regex::Regex::new("fixture");
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/io_review.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-REGEX-COMPILE-IN-LOOP",
            &["let compiled =", "let byte_pattern ="][..],
        ),
        (
            "P-CLIENT-PER-REQUEST",
            &["let client =", "let blocking_client ="][..],
        ),
        (
            "P-RUST-FLUSH-IN-LOOP",
            &["std::io::Write::flush", "tokio::io::AsyncWriteExt::flush"][..],
        ),
        (
            "P-RUST-INTERVAL-RECREATED-IN-LOOP",
            &["let timer =", "let timer_at ="][..],
        ),
        (
            "P-RUST-UNBUFFERED-FILE-BYTES",
            &["let bytes =", "let bytes2 ="][..],
        ),
        (
            "P-RUST-HTTP-FULL-BODY-BUFFER",
            &["let body =", "let text =", "let json ="][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_trivial_abstraction_boundaries() {
    let source = r#"
async fn constant() -> u32 { 42 }
async fn unit() { () }
pub async fn public_contract() -> u32 { 42 }
#[allow(dead_code)]
async fn attributed() -> u32 { 42 }
async fn captures(value: u32) -> u32 { value }
async fn actual() -> u32 { work().await }
async fn generic<T>() -> u32 { 42 }
async fn inferred() -> u32 { compute() }
fn save(_value: Data) -> Result<(), Error> { Ok(()) }
fn reset(_: Data, _mode: Mode) -> std::result::Result<(), Error> { Ok(()) }
fn intentional(value: Data) -> Result<(), Error> { Ok(()) }
fn no_input() -> Result<(), Error> { Ok(()) }
pub fn public_noop(_value: Data) -> Result<(), Error> { Ok(()) }
fn uses_input(_value: Data) -> Result<(), Error> { check(_value)?; Ok(()) }
fn custom(_value: Data) -> custom::Result<(), Error> { Ok(()) }
async fn wrappers(value: u32) {
    let literal = async { 42u32 }.await;
    let unit = async { () }.await;
    let moving = async move { 42u32 }.await;
    let work = async { load().await }.await;
    let boxed = Box::pin(async { load().await }).await;
    let boxed_move = std::boxed::Box::pin(async move { value }).await;
    let stored = Box::pin(async { load().await });
    let result = stored.await;
    let custom = custom::Box::pin(async { load().await }).await;
    let future = Box::pin(other_future).await;
    let equal = if condition() { 42u32 } else { 42u32 };
    let same_text = if ready { "same" } else { "same" };
    let different = if ready { 1 } else { 2 };
    let effects = if ready { work(); 1 } else { 1 };
    let binding = if let Some(value) = value { 1 } else { 1 };
}
#[cfg(test)]
async fn fixture() -> u32 { 42 }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/abstraction.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-CONSTANT-ASYNC-FUNCTION",
            &["async fn constant()", "async fn unit()"][..],
        ),
        (
            "P-RUST-IGNORED-ARGUMENT-SUCCESS",
            &["fn save(", "fn reset("][..],
        ),
        (
            "P-RUST-IMMEDIATE-CONSTANT-ASYNC",
            &["let literal =", "let unit ="][..],
        ),
        (
            "P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT",
            &["let boxed =", "let boxed_move ="][..],
        ),
        (
            "P-RUST-IDENTICAL-CONSTANT-BRANCHES",
            &["let equal =", "let same_text ="][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn http_response_length_preflight_is_not_a_streaming_budget() {
    let source = r#"
const LIMIT: usize = 1024 * 1024;
async fn read(response: reqwest::Response) -> Result<Bytes, Error> {
    if response.content_length().is_some_and(|length| length > LIMIT as u64) {
        return Err(Error::TooLarge);
    }
    let full_bytes = response.bytes().await.map_err(convert)?;
    if full_bytes.len() > LIMIT { return Err(Error::TooLarge); }
    Ok(full_bytes)
}
struct Owner;
impl Owner {
    async fn read(&self, reply: ::reqwest::Response, max: u64) -> Result<String, Error> {
        if reply.content_length().is_some_and(|length| length > max) { return Err(Error::TooLarge); }
        let full_text = reply.text().await?;
        Ok(full_text)
    }
}
trait OwnerContract {
    async fn read(reply: reqwest::Response) -> Result<Payload, Error> {
        if reply.content_length().is_some_and(|length| length > 1024) { return Err(Error::TooLarge); }
        let full_json = reply.json::<Payload>().await?;
        Ok(full_json)
    }
}
async fn buffered(mut response: reqwest::Response) -> Result<Vec<u8>, Error> {
    if response.content_length().is_some_and(|length| length > LIMIT as u64) { return Err(Error::TooLarge); }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len().saturating_add(chunk.len()) > LIMIT { return Err(Error::TooLarge); }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
async fn other_type(response: custom::Response) -> Result<Bytes, Error> {
    if response.content_length().is_some_and(|length| length > LIMIT as u64) { return Err(Error::TooLarge); }
    let custom = response.bytes().await?;
    Ok(custom)
}
async fn different_response(first: reqwest::Response, second: reqwest::Response) -> Result<Bytes, Error> {
    if first.content_length().is_some_and(|length| length > LIMIT as u64) { return Err(Error::TooLarge); }
    let unrelated = second.bytes().await?;
    Ok(unrelated)
}
async fn shadowed(response: reqwest::Response) -> Result<Bytes, Error> {
    if response.content_length().is_some_and(|length| length > LIMIT as u64) { return Err(Error::TooLarge); }
    let response = bounded(response);
    let custom = response.bytes().await?;
    Ok(custom)
}
async fn ignored_length(response: reqwest::Response) -> Result<Bytes, Error> {
    if response.content_length().is_some_and(|length| length > LIMIT as u64) { log(); }
    let custom = response.bytes().await?;
    Ok(custom)
}
#[cfg(test)]
async fn fixture(response: reqwest::Response) -> Result<Bytes, Error> {
    if response.content_length().is_some_and(|length| length > LIMIT as u64) { return Err(Error::TooLarge); }
    let custom = response.bytes().await?;
    Ok(custom)
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/http_limits.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-HTTP-FULL-BODY-BUFFER")
        .map(|f| f.line)
        .collect();
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.trim_start().starts_with("let full_"))
        .map(|(line, _)| line + 1)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn ast_rust_engineering_reviews_stream_limits_and_repeated_io() {
    let source = r#"
async fn fetch() {
    let first = reqwest::get("https://example.invalid/a").await?;
    let second = reqwest::get("https://example.invalid/b").await?;
    observe(&first, &second);
    let repeated1 = reqwest::get("https://example.invalid/a").await?;
    let repeated2 = reqwest::get("https://example.invalid/a").await?;
    observe(&repeated1, &repeated2);
    let dynamic1 = reqwest::get(url).await?;
    let dynamic2 = reqwest::get(other_url).await?;
    for item in items {
        let same_file = tokio::fs::read("config.json").await?;
        let same_open = std::fs::File::open("cache.bin")?;
        let dynamic = tokio::fs::read(item).await?;
        let custom = custom::fs::read("config.json").await?;
        std::fs::File::sync_all(&file)?;
        tokio::fs::File::sync_data(&file).await?;
        let request = reqwest::get(url).await?;
        let blocking_request = reqwest::blocking::get(url)?;
        let delayed = || { std::fs::read("later"); };
        let custom = custom::File::sync_all(&file);
    }
    for item in { let once = std::fs::read("once"); items } {}
    std::fs::File::sync_all(&file)?; // outside
    let count = std::io::Read::read_to_end(&mut std::fs::File::open(path)?, &mut buffer);
    let socket = std::net::TcpStream::connect(address)?.read_to_string(&mut text);
    let async_file = tokio::io::AsyncReadExt::read_to_end(&mut tokio::fs::File::open(path).await?, &mut buffer).await?;
    let async_socket = tokio::net::TcpStream::connect(address).await?.read_to_end(&mut buffer).await?;
    let bounded = std::fs::File::open(path)?.take(4096).read_to_end(&mut buffer);
    let bounded_async = tokio::net::TcpStream::connect(address).await?.take(4096).read_to_end(&mut buffer).await?;
    let stored = reader.read_to_end(&mut buffer);
    let custom = custom::File::open(path)?.read_to_end(&mut buffer);
    let custom = custom::Read::read_to_end(&mut std::fs::File::open(path)?, &mut buffer);
    let odd = reqwest::get(url).await?.bytes::<u8>().await?;
    let json = reqwest::get(url).await?.json::<Payload>().await?;
}
#[cfg(test)]
async fn fixture() {
    for item in items { let _ = tokio::fs::read("fixture").await; }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/io_limits.rs"), source);
    for (rule, expected) in [
        ("P-RUST-SEQUENTIAL-HTTP-GET", &["let second ="][..]),
        (
            "P-RUST-REPEATED-FILE-READ",
            &["let same_file =", "let same_open ="][..],
        ),
        (
            "P-RUST-FILE-SYNC-IN-LOOP",
            &[
                "std::fs::File::sync_all(&file)?;",
                "tokio::fs::File::sync_data(&file).await?;",
            ][..],
        ),
        (
            "P-RUST-FULL-STREAM-BUFFER",
            &[
                "let count =",
                "let socket =",
                "let async_file =",
                "let async_socket =",
            ][..],
        ),
        (
            "P-CLIENT-PER-REQUEST",
            &["let request =", "let blocking_request ="][..],
        ),
        ("P-RUST-HTTP-FULL-BODY-BUFFER", &["let json ="][..]),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                !line.contains("// outside")
                    && expected
                        .iter()
                        .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup() {
    let source = r#"
fn collections() {
    for key in keys {
        let found = values.as_slice().contains(&key);
        let indexed = set.contains(&key);
        let deferred = || values.as_slice().contains(&key);
    }
    let once = values.as_slice().contains(&key);
    let overlap = left.iter().filter(|item| right.as_slice().contains(*item));
    let indexed = left.iter().filter(|item| set.contains(*item));
    let unrelated = left.iter().filter(|item| right.as_slice().contains(&other));
    let found = values.clone().into_iter().find(|item| matches(item));
    let exists = values.clone().into_iter().any(|item| matches(item));
    let borrowed = values.iter().find(|item| matches(item));
    let needed = values.clone().into_iter().collect::<Vec<_>>();
    values.sort_by_key(|item| item.to_string());
    values.sort_unstable_by_key(|item| item.to_string());
    values.sort_by_cached_key(|item| item.to_string());
    values.sort_by_key(|item| item.id);
    for item in source {
        if !unique.contains(&item) { unique.push(item); } // dedup
    }
    for item in source {
        if !unique.contains(&item) { other.push(item); }
    }
    for item in source {
        if !unique.contains(&other) { unique.push(item); }
    }
    for item in source {
        if seen.insert(item) { unique.push(item); }
    }
    if !map.contains_key(&key) { map.insert(key.clone(), value); } // same key
    if !map.contains_key(&key) { map.insert(other_key, value); }
    if !map.contains_key(&key) { mutate(); map.insert(key, value); }
    if !map.contains_key(&key) { if ready { map.insert(key, value); } }
    if !map.contains_key("literal") { map.insert("literal", value); } // same literal
    if !map.contains_key("literal") { map.insert("different", value); }
    if !map.contains_key(&key) { other.insert(key, value); }
    if !map.as_ref().contains_key(&key) { map.as_mut().insert(key, value); }
    if !map.contains_key(&key) { map.insert(key, value); } else { notify(); }
}
#[cfg(test)]
fn fixture() {
    for key in keys { values.as_slice().contains(&key); }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/algorithms.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-SLICE-MEMBERSHIP-IN-LOOP",
            &["let found = values.as_slice()"][..],
        ),
        ("P-RUST-LINEAR-MEMBERSHIP-FILTER", &["let overlap ="][..]),
        (
            "P-RUST-CLONE-BEFORE-SEARCH",
            &["let found = values.clone()", "let exists ="][..],
        ),
        (
            "P-RUST-ALLOCATING-SORT-KEY",
            &[
                "values.sort_by_key(|item| item.to_string())",
                "values.sort_unstable_by_key(|item| item.to_string())",
            ][..],
        ),
        (
            "P-RUST-LINEAR-DEDUP-LOOP",
            &["if !unique.contains(&item) { unique.push(item); } // dedup"][..],
        ),
        (
            "P-RUST-HASHMAP-DOUBLE-LOOKUP",
            &[
                "if !map.contains_key(&key) { map.insert(key.clone(), value); } // same key",
                "if !map.contains_key(\"literal\") { map.insert(\"literal\", value); } // same literal",
            ][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn ast_rust_engineering_reviews_input_independent_contracts_and_forwarding() {
    let source = r#"
fn validate_payload(_payload: &Data) -> bool { true }
fn authorize(_: User, _: Action) -> bool { false }
fn validate_real(payload: &Data) -> bool { payload.is_valid() }
fn validate_named(payload: &Data) -> bool { true }
fn feature_disabled() -> bool { false }
fn unrelated(_payload: &Data) -> bool { true }
pub fn validate_public(_payload: &Data) -> bool { true }
#[allow(dead_code)]
fn validate_attributed(_payload: &Data) -> bool { true }
fn lookup_record(_key: Key) -> Option<Data> { None }
fn list_records(_: Query) -> Vec<Data> { Vec::new() }
fn search_records(_query: Query) -> std::vec::Vec<Data> { vec![] }
fn lookup_real(key: Key) -> Option<Data> { store.get(key) }
fn lookup_custom(_key: Key) -> custom::Option<Data> { None }
fn empty_default(_key: Key) -> Option<Data> { None }
fn forwarding(value: Data, mode: Mode) -> Result<Data, Error> { backend::run(value, mode) }
unsafe fn unchecked(value: Data) -> Result<Data, Error> { backend::run(value) }
fn swapped(value: Data, mode: Mode) -> Result<Data, Error> { backend::run(mode, value) }
fn changed(value: Data) -> Result<Data, Error> { backend::run(value.clone()) }
fn local_call(value: Data) -> Result<Data, Error> { run(value) }
pub fn public_forward(value: Data) -> Result<Data, Error> { backend::run(value) }
impl Store for Adapter {
    fn save(&self, _value: Data) -> Result<(), Error> { Ok(()) }
    fn update(&mut self, _: Key, _: Data) -> Result<(), Error> { Ok(()) }
    fn find_record(&self, _key: Key) -> Option<Data> { None }
    fn validate_record(&self, _: &Data) -> bool { true }
    fn flush(&self) -> Result<(), Error> { Ok(()) }
    fn unrelated(&self, _: Data) -> Result<(), Error> { Ok(()) }
    fn remove(&self, key: Key) -> Result<(), Error> { backend::remove(key) }
}
#[cfg(test)]
fn validate_fixture(_: Data) -> bool { true }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/contracts.rs"), source);
    for (rule, expected) in [
        (
            "P-RUST-CONSTANT-VALIDATION",
            &[
                "fn validate_payload(",
                "fn authorize(",
                "fn validate_record(",
            ][..],
        ),
        (
            "P-RUST-EMPTY-LOOKUP-CONTRACT",
            &[
                "fn lookup_record(",
                "fn list_records(",
                "fn search_records(",
                "fn find_record(",
            ][..],
        ),
        ("P-RUST-PASSTHROUGH-FUNCTION", &["fn forwarding("][..]),
        (
            "P-RUST-IGNORED-ARGUMENT-SUCCESS",
            &["fn save(", "fn update("][..],
        ),
    ] {
        let expected_lines: Vec<_> = source
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                expected
                    .iter()
                    .any(|prefix| line.trim_start().starts_with(*prefix))
            })
            .map(|(index, _)| index + 1)
            .collect();
        let mut actual: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                assert_eq!(finding.evidence, rustok_doctor::Evidence::Ast);
                finding.line
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected_lines, "{rule}");
    }
}

#[test]
fn reference_counting_review_stops_on_shadowing_conditional_and_incomplete_uses() {
    let source = r#"
fn clean() {
    let owner = std::sync::Arc::new(value);
    owner.as_ref();
}
fn shadowed() {
    let owner = std::sync::Arc::new(value);
    owner.as_ref();
    let owner = other;
    owner.as_ref();
}
fn conditional() {
    let owner = std::sync::Arc::new(value);
    owner.as_ref();
    #[cfg(feature = "share")]
    owner.clone();
}
fn nested() {
    let owner = std::sync::Arc::new(value);
    owner.as_ref();
    if condition {
        #[cfg(feature = "share")]
        owner.clone();
    }
}
"#;
    let rule = "P-RUST-REFERENCE-COUNTING-OVERUSE";
    let findings = rustok_doctor::scan_source(Path::new("src/ownership.rs"), source);
    let actual: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == rule)
        .map(|finding| finding.line)
        .collect();
    assert_eq!(actual, [3]);

    // Never report a candidate when its complete suffix exceeds the budget,
    // even if all inspected prefix statements look harmless.
    let mut long =
        String::from("fn long() {\nlet owner = std::sync::Arc::new(value);\nowner.as_ref();\n");
    for _ in 0..64 {
        long.push_str("let unrelated = 0;\n");
    }
    long.push_str("owner.clone();\n}\n");
    let findings = rustok_doctor::scan_source(Path::new("src/ownership.rs"), &long);
    assert!(findings.iter().all(|finding| finding.pattern_id != rule));
}

#[test]
fn event_discard_is_advisory_and_excludes_propagated_results() {
    let source = r#"async fn run() -> Result<(), Error> {
    let _ = outbox.publish(event).await?;
    let _ = outbox.publish(event)
        .await?;
    let _ = outbox.publish(event).await;
    outbox.publish(event).await.ok();
    Ok(())
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let event_findings: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-SILENT-EVENT-DISCARD")
        .collect();
    assert_eq!(
        event_findings
            .iter()
            .map(|finding| finding.line)
            .collect::<Vec<_>>(),
        [5, 6]
    );
    assert!(
        event_findings
            .iter()
            .all(|finding| finding.confidence == rustok_doctor::Confidence::Heuristic)
    );
}

#[test]
fn nil_uuid_comparison_is_an_idiom_review_not_a_proven_defect() {
    let source = r#"fn is_missing(id: Uuid) -> bool {
    id == Uuid::nil()
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let finding = findings
        .iter()
        .find(|finding| finding.pattern_id == "P-NIL-UUID-COMPARE")
        .expect("nil UUID comparison candidate");
    assert_eq!(finding.severity, rustok_doctor::Severity::Medium);
    assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
}

#[test]
fn length_conversion_advice_preserves_the_target_type() {
    let source = r#"fn lengths(items: &[u8]) {
    let a = u64::try_from(items.len()).unwrap();
    let b = usize::try_from(items.len()).unwrap();
    let c = i64::try_from(items.len()).unwrap();
    let d = u32::try_from(items.len()).expect("fits");
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let conversions: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TRY-FROM-LEN-PANIC")
        .collect();
    assert_eq!(conversions.len(), 4);
    for (finding, severity) in conversions.iter().zip([
        rustok_doctor::Severity::Medium,
        rustok_doctor::Severity::Medium,
        rustok_doctor::Severity::High,
        rustok_doctor::Severity::High,
    ]) {
        assert_eq!(finding.severity, severity);
        assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
    }
    assert!(
        conversions[3]
            .suggested_fix
            .as_deref()
            .unwrap()
            .contains("Preserve the target integer type")
    );
}

#[test]
fn include_scan_accepts_rust_string_literals_and_macro_delimiters() {
    let source = r####"const SAMPLE: &str = r##"include!(r#"fake.rs"#);"##;
include!(r#"raw.rs"#);
include!["escaped\u{2e}rs"];
include! { "braced.rs" }
include!("with-comma.rs",);
include!(/* real comment */ r"comment.rs");
include!(concat!("dynamic", ".rs"));
include!("not-a-rust-file.txt");
include!(b"byte.rs");
include!(c"c-string.rs");
"####;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let includes: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ZERO-INCLUDE")
        .collect();
    assert_eq!(
        includes
            .iter()
            .map(|finding| finding.line)
            .collect::<Vec<_>>(),
        [2, 3, 4, 5, 6]
    );
    for (finding, module) in
        includes
            .iter()
            .zip(["raw", "escaped", "braced", "with-comma", "comment"])
    {
        let fix = finding.suggested_fix.as_deref().unwrap();
        if module == "with-comma" {
            assert!(fix.contains("valid Rust module identifier"));
        } else {
            assert!(fix.contains(&format!("Declare mod {module};")));
        }
        assert_eq!(finding.confidence, rustok_doctor::Confidence::High);
    }
}

#[test]
fn include_scan_distinguishes_standard_macros_from_explicit_custom_paths() {
    let source = r#"
mod local {
    macro_rules! include { ($name:literal) => {const LABEL: &str = $name;}; }
    pub(crate) use include;
}
local::include!("report_name.rs");
crate::local /* qualifier */ ::
    include!("local_multiline.rs");
other::std::include!("nested_custom.rs");
mód::r#include!("unicode_custom.rs");
::third_party::include!("external.rs");
std::include!("actual_std.rs");
::core /* qualifier */ ::
    include!("actual_core.rs");
include!("actual_bare.rs");
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/macros.rs"), source);
    let includes = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ZERO-INCLUDE")
        .map(|finding| (finding.line, finding.message.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        includes.iter().map(|(line, _)| *line).collect::<Vec<_>>(),
        [12, 14, 15],
        "{includes:?}"
    );
    for ((_, message), filename) in
        includes
            .iter()
            .zip(["actual_std.rs", "actual_core.rs", "actual_bare.rs"])
    {
        assert!(message.contains(filename), "{message}");
    }
}

#[test]
fn include_scan_preserves_all_occurrences_on_the_same_line() {
    let source = r##"const SAMPLE: &str = r#"include!("fake.rs");"#;
include!("first.rs"); include!("second.rs"); include!("first.rs");
mod pricing_shim {}
include!("third.rs"); include!("fourth.rs");
"##;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let includes: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-ZERO-INCLUDE")
        .collect();
    assert_eq!(
        includes
            .iter()
            .map(|finding| finding.line)
            .collect::<Vec<_>>(),
        [2, 2, 2, 4, 4]
    );
    for (finding, name) in includes
        .iter()
        .zip(["first", "second", "first", "third", "fourth"])
    {
        assert!(finding.message.contains(&format!("{name}.rs")));
        assert_eq!(finding.confidence, rustok_doctor::Confidence::High);
    }
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-SHADOW-MACRO-HIJACK")
            .count(),
        2
    );
}

#[test]
fn include_scan_preserves_multiline_positions_and_ignores_literal_text() {
    let source = r##"const EXAMPLE: &str = r#"include!("fake.rs");"#;
fn unrelated() { let unrelated_shim = 1; }
include!(
    "first.rs"
);
mod pricing_shim {}
include!("second.rs");
"##;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let includes: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-ZERO-INCLUDE")
        .map(|f| f.line)
        .collect();
    assert_eq!(includes, [3, 7]);
    let shadow: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-SHADOW-MACRO-HIJACK")
        .collect();
    assert_eq!(shadow.len(), 1);
    assert_eq!(shadow[0].line, 7);
    assert_eq!(shadow[0].confidence, rustok_doctor::Confidence::Heuristic);
}

#[test]
fn lease_owner_format_is_a_review_candidate_not_proof_of_collision() {
    let source = r#"fn run() {
    claim_lease(format!("worker-{}", instance_id));
    let example = "claim_lease(format!(\"worker-{}\", id))";
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let leases: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-DISTRIBUTED-LEASE-OWNER")
        .collect();
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].line, 2);
    assert_eq!(leases[0].confidence, rustok_doctor::Confidence::Heuristic);
}

#[test]
fn unsafe_rationale_requires_a_real_comment_at_the_correct_block() {
    let source = r##"fn run(p: *const u32) {
    let missing = unsafe { let _ = "SAFETY: fake"; *p };
    // SAFETY: pointer must remain valid for this access.
    let documented = unsafe { *p };
    let unrelated = unsafe { *p };
    /* SAFETY: next access uses the same valid pointer. */
    let block_comment = unsafe { *p };
    let inside = unsafe {
        /* SAFETY: pointer is valid for this access. */
        *p
    };
}
"##;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let missing: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNSAFE-BLOCK-INVARIANT")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(missing, [2, 5]);
}

#[test]
fn unsafe_rationale_matches_a_leading_case_insensitive_label_not_prose() {
    let source = r#"fn run(p: *const u32) {
    // Safety: p points at a valid initialized u32.
    let documented = unsafe { *p };
    // safety: same valid allocation.
    let lower = unsafe { *p };
    /* sAfEtY: same valid allocation. */
    let mixed = unsafe { *p };
    /*
     * Safety: same valid allocation.
     */
    let multiline = unsafe { *p };
    // UNSAFETY: merely mentioning a label does not establish a rationale.
    let misleading = unsafe { *p };
    // TODO: add SAFETY: explanation.
    let pending = unsafe { *p };
    // Not a SAFETY: comment.
    let prose = unsafe { *p };
    let literal = unsafe { let _ = "Safety: not a comment"; *p };
    let documented_inside = unsafe {
        // Safety: p is still valid.
        *p
    };
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let missing: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RUST-UNSAFE-BLOCK-INVARIANT")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(missing, [13, 15, 17, 18]);
}

#[test]
fn production_ast_visitors_exclude_nested_test_only_expressions() {
    let source = r#"extern "C" fn test_only_panic() {
    #[cfg(test)]
    { panic!("fixture"); }
    match value {
        #[cfg(test)]
        0 => maybe().unwrap(),
        _ => (),
    }
}
extern "C" fn production_panic() {
    #[cfg(any(test, feature = "optional"))]
    panic!("also production");
}
impl Drop for Resource {
    fn drop(&mut self) {
        #[cfg(test)]
        { std::thread::sleep(duration); panic!("fixture"); }
        match value {
            #[cfg(test)]
            0 => std::thread::sleep(duration),
            _ => (),
        }
        std::thread::sleep(duration);
    }
}
async fn select_review() {
    #[cfg(test)]
    { tokio::select! { _ = writer.write_all(bytes) => {} } }
    tokio::select! { _ = writer.write_all(bytes) => {} }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    for (rule, lines) in [
        ("P-RUST-FFI-UNWIND-BOUNDARY", &[10][..]),
        ("P-RUST-DROP-BLOCKING", &[23][..]),
        ("P-RUST-DROP-PANIC", &[][..]),
        ("P-RUST-SELECT-CANCEL-UNSAFE", &[29][..]),
    ] {
        let actual: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == rule)
            .map(|f| f.line)
            .collect();
        assert_eq!(actual, lines, "{rule}");
    }
}

#[test]
fn lock_order_index_uses_earlier_methods_and_respects_conditional_barriers() {
    let source = r#"impl Store {
    fn first(&self) {
        let a = self.a.lock();
        let b = self.b.lock();
    }
    fn same_order(&self) {
        let a = self.a.lock();
        let b = self.b.lock();
    }
    fn conditional(&self) {
        let b = self.b.lock();
        #[cfg(feature = "release")]
        drop(b);
        let a = self.a.lock();
    }
    fn shadow(&self) {
        let b = self.b.lock();
        let b = 0;
        drop(b);
        let a = self.a.lock();
    }
    #[cfg(feature = "other")]
    fn conditional_method(&self) {
        let b = self.b.lock();
        let a = self.a.lock();
    }
    fn reverse(&self) {
        let b = self.b.lock();
        let a = self.a.lock();
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/store.rs"), source);
    let cycles: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-LOCK-ORDER-CYCLE")
        .collect();
    assert_eq!(cycles.len(), 1);
    assert_eq!(cycles[0].line, 29);
    assert!(cycles[0].message.contains("'first'"));
    assert!(cycles[0].message.contains("'reverse'"));
}

#[test]
fn thiserror_sources_follow_field_selection_not_textual_proximity() {
    let source = r#"#[derive(
    Debug, thiserror::Error
)]
struct TextError {
    source: String,
}
#[derive(thiserror::Error)]
struct RawText { r#source: String }
#[derive(thiserror::Error)]
struct ExplicitCause {
    source: String,
    #[source]
    cause: std::io::Error,
}
#[derive(thiserror::Error)]
enum Variants {
    Text { source: Box<str> },
    Raw { r#source: String },
    Explicit { #[source] details: String },
    Borrowed { source: &'static str },
    Real { source: std::io::Error },
}
#[derive(thiserror::Error)]
struct InvalidAttribute {
    #[source(false)]
    source: String,
}
struct Ordinary { source: String }
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/errors.rs"), source);
    let collisions: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-THISERROR-SOURCE-FIELD-COLLISION")
        .collect();
    assert_eq!(
        collisions.iter().map(|f| f.line).collect::<Vec<_>>(),
        [5, 17, 19, 20, 26]
    );
    assert!(
        collisions
            .iter()
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic)
    );
    assert!(collisions.iter().all(|f| {
        f.evidence == rustok_doctor::Evidence::Ast
            && !f
                .suggested_fix
                .as_deref()
                .unwrap_or("")
                .contains("source(false)")
    }));
}

#[test]
fn ast_execution_context_does_not_leak_into_nested_const_or_static_items() {
    // Syntactic fixtures deliberately exercise calls irrespective of const evaluation.
    let source = r#"async fn run() {
    loop {
        const C: () = {
            std::thread::sleep(duration);
            let scratch = Vec::with_capacity(8);
        };
        static S: () = {
            std::fs::read(path);
            let scratch = Vec::with_capacity(8);
        };
        std::thread::sleep(duration);
        let scratch = Vec::with_capacity(8);
        break;
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/runtime.rs"), source);
    for (rule, expected) in [
        ("P-SYNC-SLEEP-AWAIT", &[11][..]),
        ("P-BLOCKING-IO-IN-ASYNC", &[][..]),
        ("P-RUST-REUSE-HOT-ALLOCATIONS", &[12][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == rule && f.evidence == rustok_doctor::Evidence::Ast)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{rule}");
    }
}

#[test]
fn ast_test_only_array_and_repeat_expressions_do_not_leak_into_production() {
    let source = r#"async fn run() {
    #[cfg(test)]
    [std::fs::read(path)];
    #[cfg(test)]
    [std::thread::sleep(duration); 1];
    #[cfg(any(test, feature = "optional"))]
    [std::fs::read(path)];
    [std::thread::sleep(duration); 1];
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/runtime.rs"), source);
    for (rule, expected) in [
        ("P-BLOCKING-IO-IN-ASYNC", &[7][..]),
        ("P-SYNC-SLEEP-AWAIT", &[8][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == rule && f.evidence == rustok_doctor::Evidence::Ast)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{rule}");
    }
}

#[test]
fn async_blocking_io_respects_execution_boundaries() {
    let source = r#"async fn outer() {
    std::thread::sleep(duration);
    std::fs::read(path);
    let builder = std::process::Command::new("tool");
    std::process::Command::new("tool").arg("arg").output();
    let later = || { std::thread::sleep(duration); std::fs::read(path); };
    tokio::task::spawn_blocking(|| std::fs::read(path)).await;
    fn nested() { std::thread::sleep(duration); std::fs::read(path); }
    let future = async { std::fs::read(path); };
}
fn sync() {
    let future = async { std::thread::sleep(duration); };
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/runtime.rs"), source);
    for (rule, expected) in [
        ("P-SYNC-SLEEP-AWAIT", &[2, 12][..]),
        ("P-BLOCKING-IO-IN-ASYNC", &[3, 5, 9][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == rule)
            .map(|f| {
                assert_eq!(f.evidence, rustok_doctor::Evidence::Ast);
                f.line
            })
            .collect();
        assert_eq!(lines, expected, "{rule}");
    }
}

#[test]
fn imported_filesystem_calls_are_reviewed_only_in_direct_async_roots() {
    let source = r#"
use std::{fs::{self as disk, File}, path::Path};
async fn cleanup(path: &Path) -> Result<(), Error> {
    disk::create_dir(path)?; // report
    if needed() { disk::remove_dir_all(path)?; } // report
    Ok(())
}
impl Worker {
    async fn inspect(&self, path: &Path) -> Result<(), Error> {
        let size = disk::metadata(path)?.len(); // report
        let input = disk::File::open(path)?; // report
        use_result(size, input)
    }
}
async fn offload(path: &Path) {
    tokio::task::spawn_blocking(|| disk::remove_dir_all(path)).await;
    let later = || disk::read(path);
    let deferred = async { disk::read(path) };
}
async fn local_import(path: &Path) {
    use tokio::fs as disk;
    disk::read(path).await;
}
async fn generic_shadow<disk>(path: &Path) {
    disk::read(path);
}
#[tokio::main]
async fn main() { disk::read("entry-point"); }
#[cfg(test)]
async fn fixture() { disk::read("fixture"); }
fn synchronous(path: &Path) { disk::read(path); }
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/service.rs"), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-BLOCKING-IO-IN-ASYNC")
            .map(|f| {
                assert_eq!(f.confidence, rustok_doctor::Confidence::Heuristic);
                f.line
            })
            .collect::<Vec<_>>()
    };
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    assert_eq!(scan(source), expected);
    assert!(
        scan(&source.replace(
            "use std::{fs::{self as disk, File}, path::Path};",
            "use tokio::{fs as disk};"
        ))
        .is_empty()
    );
    assert!(
        scan(&source.replace(
            "use std::{fs::{self as disk, File}, path::Path};",
            "mod std {}
use std::{fs::{self as disk, File}, path::Path};"
        ))
        .is_empty()
    );
    assert!(scan(&format!("use custom as std;\n{source}")).is_empty());
    assert!(scan(&format!("use custom::*;\n{source}")).is_empty());
}

#[test]
fn configured_http_client_fallback_requires_real_builder_and_options() {
    let source = r#"
use reqwest::{Client, Method};
fn historical() {
    let client = Client::builder().timeout(timeout).redirect(reqwest::redirect::Policy::none()).build().unwrap_or_default(); // report
}
fn qualified() {
    let client = reqwest::Client::builder().timeout(timeout).build().unwrap_or_default(); // report
}
#[cfg(feature = "http")]
mod adapter {
    impl Verifier {
        fn new() -> Self {
            Self { client: reqwest::Client::builder().timeout(timeout).build().unwrap_or_default() } // report
        }
    }
}
fn no_options() { let client = reqwest::Client::builder().build().unwrap_or_default(); }
fn custom() { let client = custom::Client::builder().timeout(timeout).build().unwrap_or_default(); }
fn unrelated() { let value = something.build().unwrap_or_default(); }
fn propagated() { let client = Client::builder().timeout(timeout).build()?; }
fn generic<Client>() { let client = Client::builder().timeout(timeout).build().unwrap_or_default(); }
fn local() { use custom::Client; let client = Client::builder().timeout(timeout).build().unwrap_or_default(); }
#[cfg(test)]
mod tests { fn fixture() { let client = reqwest::Client::builder().timeout(timeout).build().unwrap_or_default(); } }
"#;
    let scan = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/client.rs"), source)
            .into_iter()
            .filter(|finding| {
                finding.rule_name == "Configured HTTP Client Build Error Replaced by Default"
            })
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    assert_eq!(scan(source), expected);
    assert!(scan("fn unimported() { let c = Client::builder().timeout(timeout).build().unwrap_or_default(); }").is_empty());
    assert!(scan("use custom as reqwest; fn wrong() { let c = reqwest::Client::builder().timeout(timeout).build().unwrap_or_default(); }").is_empty());
}

#[test]
fn build_file_read_to_write_keeps_one_finding_with_proven_consequence() {
    let source = r#"use std::fs;
fn main() -> Result<(), Error> {
    let content = fs::read(src).unwrap_or_default();
    fs::write(dest, content)?;
    Ok(())
}
"#;
    let scan = |source: &str, path: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|finding| finding.rule_name == "Filesystem Read Error Replaced by Empty Data")
            .collect::<Vec<_>>()
    };
    let findings = scan(source, "build.rs");
    assert_eq!(findings.len(), 1);
    assert!(findings[0].message.contains("write at line 4"));
    assert!(!scan(source, "src/lib.rs")[0].message.contains("reaches"));
    for after in [
        "audit(&content); fs::write(dest, content)?;",
        "let content = other(); fs::write(dest, content)?;",
    ] {
        let findings = scan(
            &source.replace("fs::write(dest, content)?;", after),
            "build.rs",
        );
        assert_eq!(findings.len(), 1);
        assert!(!findings[0].message.contains("reaches"));
    }
    assert!(scan(&source.replace(".unwrap_or_default()", "?"), "build.rs").is_empty());
}

#[test]
fn file_read_defaults_preserve_error_review_for_explicit_std_imports() {
    let source = r#"use std::{fs::{self as disk, File}, path::Path};
use std::fs;
fn build(path: &Path) -> Result<(), Error> {
    if missing_destination {
        let bytes = disk::read(path).unwrap_or_default(); // report
        write(bytes)?;
    }
    let text = fs::read_to_string(path).unwrap_or_default(); // report
    let qualified = std::fs::read(path).unwrap_or_default(); // report
    let good = std::fs::read(path)?;
    let checked = disk::read(path).unwrap_or_else(|error| panic!("{error}"));
    let retained = disk::read(path);
    let custom = custom::fs::read(path).unwrap_or_default();
    let deferred = || disk::read(path).unwrap_or_default();
    let later = async { disk::read(path).unwrap_or_default() };
    Ok(())
}
impl Owner {
    async fn load(&self, path: &Path) {
        let bytes = disk::read(path).unwrap_or_default(); // report
        let data = tokio::fs::read(path).await.unwrap_or_default();
    }
    fn locally_shadowed(&self, path: &Path) {
        use custom::fs as disk;
        let bytes = disk::read(path).unwrap_or_default();
    }
}
fn generic_shadow<disk>() { let value = disk::read(path).unwrap_or_default(); }
fn generic_std<std>() { let value = std::fs::read(path).unwrap_or_default(); }
#[cfg(test)]
fn fixture() { let bytes = disk::read(path).unwrap_or_default(); }
"#;
    let scan = |source: &str| {
        syn::parse_file(source).expect("valid Rust syntax");
        rustok_doctor::scan_source(Path::new("src/build.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-IO-ERROR-DISCARDED")
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                finding.line
            })
            .collect::<Vec<_>>()
    };
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    assert_eq!(scan(source), expected);
    for (path, expected_count) in [
        ("src/lib.rs", 4),
        ("build.rs", 4),
        ("examples/build.rs", 0),
        ("tests/build.rs", 0),
    ] {
        assert_eq!(
            rustok_doctor::scan_source(Path::new(path), source)
                .iter()
                .filter(|finding| finding.pattern_id == "P-RUST-IO-ERROR-DISCARDED")
                .count(),
            expected_count,
            "{path}"
        );
    }
    assert!(
        !rustok_doctor::scan_source(
            Path::new("build.rs"),
            "fn main() { let data = loader().unwrap(); }"
        )
        .iter()
        .any(|finding| finding.pattern_id == "P-ZERO-PANIC-PROD")
    );
    let repeated_sort = "fn main() { data.sort(); data.sort(); }";
    assert!(
        rustok_doctor::scan_source(Path::new("src/lib.rs"), repeated_sort)
            .iter()
            .any(|finding| finding.pattern_id == "P-RUST-REPEATED-SORT")
    );
    assert!(
        !rustok_doctor::scan_source(Path::new("build.rs"), repeated_sort)
            .iter()
            .any(|finding| finding.pattern_id == "P-RUST-REPEATED-SORT")
    );
    assert!(scan(&format!("use custom as std;\n{source}")).is_empty());
    assert!(scan(&format!("use custom::*;\n{source}")).is_empty());
    assert_eq!(
        scan("fn build() { let bytes = std::fs::read(path).unwrap_or_default(); }"),
        [1]
    );
    assert!(
        scan("use tokio::fs; fn build() { let bytes = fs::read(path).unwrap_or_default(); }")
            .is_empty()
    );
    assert!(
        scan("mod std {} fn build() { let bytes = std::fs::read(path).unwrap_or_default(); }")
            .is_empty()
    );
}

#[test]
fn local_blocking_helpers_are_reviewed_at_async_and_drop_call_sites() {
    // Build worker materializer and job directory cleanup.
    let source = r#"use std::{fs, path::Path};
fn prepare(path: &Path) { fs::create_dir(path); }
fn walk(path: &Path) { for entry in fs::read_dir(path) {} }
fn cleanup(path: &Path) { fs::remove_dir_all(path); }
fn qualified(path: &Path) { std::fs::read(path); }
fn deferred(path: &Path) { let later = || fs::read(path); }
fn unrelated(path: &Path) { tokio::fs::read(path); }
fn transitive(path: &Path) { walk(path); }
async fn direct(path: &Path) {
    prepare(path);
    walk(path);
    qualified(path);
    deferred(path);
    unrelated(path);
    transitive(path);
    tokio::task::spawn_blocking(|| walk(path)).await;
    let later = || walk(path);
}
impl Worker {
    async fn materialize(&self, path: &Path) { walk(path); }
    fn sync(&self, path: &Path) { walk(path); }
}
impl Drop for Workspace {
    fn drop(&mut self) { cleanup(&self.path); }
}
async fn shadowed(path: &Path) {
    let walk = |_| ();
    walk(path);
}
async fn local_item(path: &Path) {
    fn walk(_path: &Path) {}
    walk(path);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/worker.rs"), source);
    let scan = |rule| {
        let mut lines: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == rule)
            .map(|finding| {
                assert_eq!(finding.confidence, rustok_doctor::Confidence::Heuristic);
                finding.line
            })
            .collect();
        lines.sort_unstable();
        lines
    };
    assert_eq!(scan("P-BLOCKING-IO-IN-ASYNC"), [10, 11, 12, 20]);
    assert_eq!(scan("P-RUST-DROP-BLOCKING"), [24]);
}

#[test]
fn blocking_helper_imports_are_not_guessed_or_followed_through_local_items() {
    let source = r#"use tokio::fs;
fn read(path: &Path) { fs::read(path); }
fn alternate(path: &Path) { use std::fs; fs::read(path); }
async fn run(path: &Path) { read(path); alternate(path); }
"#;
    assert!(
        !rustok_doctor::scan_source(Path::new("src/worker.rs"), source)
            .iter()
            .any(|f| f.pattern_id == "P-BLOCKING-IO-IN-ASYNC")
    );
}

#[test]
fn unrelated_checks_do_not_suppress_network_allocation_candidates() {
    let source = r#"fn unbounded() {
    let len = u32::from_be_bytes(buf) as usize;
    validate_header(header)?;
    let limit = MAX_OTHER;
    let capacity = len.max(32);
    let bytes = vec![0u8; len];
}
fn other_name() {
    let len = u32::from_be_bytes(buf) as usize;
    let bytes = vec![0u8; length];
}
fn bounded() {
    let len = u32::from_be_bytes(buf) as usize;
    ensure_frame_size(len, max)?;
    let bytes = Vec::with_capacity(len);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/protocol.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-UNBOUNDED-ALLOC-OOM")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [2]);
}

#[test]
fn select_review_requires_a_call_in_a_tokio_shaped_macro() {
    let source = r#"async fn run() {
    tokio::select! { _ = writer.write_all(bytes) => {} }
    custom::select! { _ = writer.write_all(bytes) => {} }
    tokio::select! { _ = operation(writer.lock) => {} }
    tokio::select! { _ = rx.recv() => { writer.write_all(bytes).await; } }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/runtime.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-SELECT-CANCEL-UNSAFE")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [2]);
}

#[test]
fn sql_interpolation_tracks_direct_appends_and_scope_sensitive_clears() {
    let source = r#"fn run(db: Db, input: &str) {
    let mut sql = String::new();
    {
        sql.push_str(&format!("SELECT {}", input));
    }
    db.execute_unprepared(&sql);
    if condition {
        sql.clear();
    }
    db.execute_unprepared(&sql);
    sql.clear();
    db.execute_unprepared(&sql);
    let fragment = format!(" WHERE id = {}", input);
    sql += &fragment;
    db.execute_unprepared(&sql);
    {
        let mut sql = String::new();
        sql.push_str(&fragment);
        db.execute_unprepared(&sql);
        sql.clear();
        db.execute_unprepared(&sql);
    }
    db.execute_unprepared(&sql);
    sql.clear();
    sql += "SELECT 1";
    db.execute_unprepared(&sql);
    sql += &format!(" WHERE id = {}", input);
    db.execute_unprepared(&sql);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/sql.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RAW-SQL-INTERP")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [6, 10, 15, 19, 23, 28]);
}

#[test]
fn sql_interpolation_follows_direct_aliases_and_nearest_shadow() {
    let source = r#"fn run(db: Db, input: &str) {
    let sql = format!("SELECT {}", input);
    let copied = sql.clone();
    let borrowed = &sql;
    db.execute_unprepared(&copied);
    db.execute_unprepared(borrowed);
    let mut assigned = "SELECT 1".to_owned();
    assigned = copied;
    db.execute_unprepared(&assigned);
    {
        let sql = "SELECT 1".to_owned();
        let clean = &sql;
        db.execute_unprepared(clean);
    }
    let moved = sql;
    db.execute_unprepared(&moved);
    assigned = "SELECT 1".to_owned();
    db.execute_unprepared(&assigned);
    let unknown = moved.as_bytes();
    db.execute_unprepared(unknown);
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/sql.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|finding| finding.pattern_id == "P-RAW-SQL-INTERP")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(lines, [5, 6, 9, 16]);
}

#[test]
fn sql_interpolation_preserves_outer_assignments_and_scans_all_calls_on_a_line() {
    let source = r##"fn write(db: Db, input: &str) {
    let mut sql = format!("SELECT {}", input);
    sql == "SELECT 1";
    db.execute_unprepared(&sql);
    {
        sql = "SELECT 1".to_owned();
    }
    db.execute_unprepared(&sql);
    sql = "SELECT 1".to_owned();
    db.execute_unprepared(&sql);
    {
        sql = alloc::format!("SELECT {}", input);
    }
    db.execute_unprepared(&sql);
    let safe = format!("SELECT {}", 1);
    db.execute_unprepared(&safe); db.execute_unprepared(&format!("SELECT {}", input));
    db.execute_unprepared(&format!("SELECT {}", "prefix".to_owned() + input + "suffix"));
    db.execute_unprepared(&format!("SELECT {}", r#"items"#));
}
"##;
    let findings = rustok_doctor::scan_source(Path::new("src/sql.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RAW-SQL-INTERP")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [4, 8, 14, 16, 17]);
}

#[test]
fn transactional_publications_respect_deferred_execution_scopes() {
    let source = r#"async fn write(txn: &DatabaseTransaction) {
    event_bus.publish(event()).await;
    let later = || event_bus.publish(event());
    let future = async { event_bus.publish(event()).await; };
    async fn nested() { event_bus.publish(event()).await; }
}
async fn announce() {
    let later = || db.begin();
    event_bus.publish(event()).await;
}
async fn independent() {
    let future = async {
        let txn = db.begin().await;
        event_publisher.publish(event()).await;
    };
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-OUTBOX-DETACHED")
        .map(|f| {
            assert_eq!(f.evidence, rustok_doctor::Evidence::Ast);
            f.line
        })
        .collect();
    assert_eq!(lines, [2, 14]);
    let method = "impl Service { async fn write(&self, tx: &DatabaseTransaction) { self.event_bus.publish(event()).await; } }";
    assert!(
        rustok_doctor::scan_source(Path::new("src/service.rs"), method)
            .iter()
            .any(|f| f.pattern_id == "P-OUTBOX-DETACHED")
    );
}

#[test]
fn lock_order_requires_direct_lock_shaped_acquisition() {
    let source = r#"impl Store {
    fn first(&self) {
        let a = self.a.lock();
        let b = self.b.lock();
    }
    fn unrelated_read(&self) {
        let b = self.b.read(buffer);
        let a = self.a.lock();
    }
    fn fallback(&self) {
        let b = self.b.lock().unwrap_or_else(|_| other());
        let a = self.a.lock();
    }
    fn real_reverse(&self) {
        let b = self.b.lock().expect("lock");
        let a = self.a.lock();
    }
}
async fn read_file() {
    let count = file.read(buffer)?;
    remote().await;
}
async fn release() {
    let guard = mutex.lock()?;
    core::mem::drop(guard);
    remote().await;
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/store.rs"), source);
    let cycles: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-LOCK-ORDER-CYCLE")
        .map(|f| f.line)
        .collect();
    assert_eq!(cycles, [16]);
    assert!(findings.iter().all(|f| f.pattern_id != "P-SYNC-LOCK-AWAIT"));
}

#[test]
fn tenant_fallback_prefers_specific_diagnostic_without_hiding_independent_identity() {
    let source = r#"fn resolve(owner: Option<Uuid>, user: Option<Uuid>, tenant: Option<Uuid>) {
    let tenant_id = owner.unwrap_or_else(uuid::Uuid::nil);
    let tenant_id = tenant.unwrap_or(uuid::Uuid::nil()); let user_id = user.unwrap_or_default();
    let tenant_id = tenant.unwrap_or_else(core::default::Default::default);
    if entity.tenant_id != tenant_id { return Err(Error::Forbidden); }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let tenant: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TENANT-FALLBACK-LEAK")
        .collect();
    assert_eq!(
        tenant.iter().map(|f| f.line).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
    assert!(
        tenant[3]
            .suggested_fix
            .as_deref()
            .unwrap_or("")
            .contains("Keep the defensive check")
    );
    let identities: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-NIL-IDENTITY-FALLBACK")
        .map(|f| f.line)
        .collect();
    assert_eq!(identities, [3]);
}

#[test]
fn invariant_comments_do_not_leak_from_completed_statements() {
    let source = r#"fn run() {
    let first = parse("fixed").expect("fixed"); // INVARIANT: first only
    let second = parse(input).expect("dynamic");
    // INVARIANT: known input
    let third = parse("fixed").expect("fixed");
    let fourth = parse(other) // INVARIANT: fourth only
        .expect("known");
    let unrelated = ready(); // INVARIANT: unrelated statement
    let fifth = parse(input)
        .expect("dynamic");
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("src/service.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-ZERO-PANIC-PROD")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [2, 3, 10]);
}

#[test]
fn test_skip_requires_unconditional_log_and_success_shaped_return() {
    let source = r#"fn scenario() {
    if absent() {
        #[cfg(feature = "log")]
        eprintln!("skipping");
        return Ok(());
    }
    if absent() {
        eprintln!("skipping");
        #[cfg(feature = "early")]
        return Ok(());
    }
    if absent() {
        eprintln!("skipping");
        return custom::Ok(());
    }
    if absent() {
        eprintln!("skipping");
        return core::result::Result::Ok(core::option::Option::None);
    }
}
"#;
    let findings = rustok_doctor::scan_source(Path::new("tests/skip.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-TEST-SKIP-AS-PASS")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [18]);
}

#[test]
fn rbac_scope_invalidity_fallback_matches_only_the_host_owner_gate() {
    const OWNER: &str = "apps/server/src/services/rbac_service.rs";
    const RULE: &str = "P-RBAC-SCOPE-INVALIDITY-FALLBACK";
    let source = r#"use super::rbac_request_scope::{permissions_for as scoped_permissions_for, checked_permissions_for};
use super::rbac_runtime::authorize_request as authorize_rbac_request;
impl RbacService {
    pub async fn has_permission(db: &Db, tenant: &Id, actor: &Id) -> Result<bool> {
        ensure_scope_authority(Some(db), tenant, actor).await?;
        if let Some(permissions) = scoped_permissions_for(tenant, actor) {
            return Ok(permissions);
        }
        let outcome = authorize_rbac_request(db, tenant, actor, Check::Single).await?;
        Ok(outcome)
    }
}
"#;
    let findings = |path: &str, text: &str| {
        rustok_doctor::scan_source(Path::new(path), text)
            .into_iter()
            .filter(|finding| finding.pattern_id == RULE)
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(findings(OWNER, source), [6]);
    assert_eq!(
        findings(
            OWNER,
            &source
                .replace(
                    "scoped_permissions_for(tenant, actor)",
                    "crate::services::rbac_request_scope::permissions_for(tenant, actor)"
                )
                .replace(
                    "authorize_rbac_request(db, tenant, actor,",
                    "super::rbac_runtime::authorize_request(db, tenant, actor,"
                ),
        ),
        [6]
    );
    for method in ["has_any_permission", "has_all_permissions"] {
        assert_eq!(
            findings(
                OWNER,
                &source.replace("has_permission(", &format!("{method}("))
            ),
            [6]
        );
    }
    let negative = [
        source.replace("scoped_permissions_for(tenant, actor)", "checked_permissions_for(tenant, actor)?"),
        source.replace("authorize_rbac_request(db, tenant, actor,", "authorize_rbac_request(db, tenant, other_actor,"),
        source.replace("let outcome = authorize_rbac_request", "ensure_scope_not_invalidated(tenant, actor)?; let outcome = authorize_rbac_request"),
        source.replace("return Ok(permissions);", "process(permissions);"),
        source.replace("Check::Single).await?", "Check::Single)"),
        source.replace("pub async fn has_permission", "pub fn has_permission"),
        source.replace("use super::rbac_request_scope::", "use unrelated::rbac_request_scope::"),
        source.replace("use super::rbac_runtime::", "use unrelated::rbac_runtime::"),
        source.replace("if let Some(permissions)", "let scoped_permissions_for = unrelated_lookup; if let Some(permissions)"),
        source.replace("if let Some(permissions)", "let authorize_rbac_request = unrelated_lookup; if let Some(permissions)"),
        source.replace("pub async fn has_permission", "#[cfg(test)] pub async fn has_permission"),
        source.replace("impl RbacService", "impl OtherService"),
        source.replace("impl RbacService", "impl OtherTrait for RbacService"),
        source.replace("has_permission(", "diagnostics("),
        source.replace("let outcome = authorize_rbac_request(db, tenant, actor, Check::Single).await?;\n        Ok(outcome)", "Err(Denied)"),
    ];
    for case in negative {
        assert!(
            findings(OWNER, &case).is_empty(),
            "unexpected match:\n{case}"
        );
    }
    assert!(findings("src/rbac_service.rs", source).is_empty());
    assert!(findings("tests/apps/server/src/services/rbac_service.rs", source).is_empty());
}

#[test]
fn tenant_cache_payload_identity_checks_both_owner_boundaries() {
    const OWNER: &str = "apps/server/src/middleware/tenant.rs";
    const RULE: &str = "P-TENANT-CACHE-PAYLOAD-IDENTITY";
    let source = r#"use crate::context::{TenantContext, TenantContextExtension};
struct CachedTenantContext;
impl TenantCacheInfrastructure {
    async fn get_or_load_with_coalescing(&self, cache_key: &str, loader: F) -> Result<TenantContext> {
        let result = self.cache_service.load_enveloped_or_fill(
            backend, cache_key, TENANT_CONTEXT_SCHEMA_VERSION, policy,
            || async move {
                let context = loader().await?;
                let cached = CachedTenantContext::from(context);
                let generated_at = now()?;
                CacheEnvelope::new(TENANT_CONTEXT_SCHEMA_VERSION, generated_at, cached)
                    .and_then(|envelope| Ok(envelope)).map_err(to_core)
            },
        ).await.map_err(to_core)?;
        match result.source { _ => {} }
        Ok(TenantContext::from(result.value))
    }
}
"#;
    let observations = |path: &str, text: &str| {
        rustok_doctor::scan_source(Path::new(path), text)
            .into_iter()
            .filter(|finding| finding.pattern_id == RULE)
            .map(|finding| finding.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(observations(OWNER, source), [9, 16]);
    let fill_checked = source.replace(
        "let cached = CachedTenantContext::from(context);",
        "validate_loaded_tenant_context(&context, identifier)?;\n                let cached = CachedTenantContext::from(context);",
    );
    let return_checked = |text: &str| {
        text.replace(
            "Ok(TenantContext::from(result.value))",
            "let context = TenantContext::from(result.value);\n        validate_loaded_tenant_context(&context, identifier).map_err(to_core)?;\n        Ok(context)",
        )
    };
    assert_eq!(observations(OWNER, &fill_checked), [17]);
    assert_eq!(observations(OWNER, &return_checked(source)), [9]);
    assert!(observations(OWNER, &return_checked(&fill_checked)).is_empty());
    let bound_without_gate = source.replace(
        "Ok(TenantContext::from(result.value))",
        "let context = TenantContext::from(result.value);\n        Ok(context)",
    );
    assert_eq!(observations(OWNER, &bound_without_gate), [9, 16]);
    assert_eq!(
        observations(
            OWNER,
            &bound_without_gate.replace("Ok(context)", "Ok(other)")
        ),
        [9]
    );

    for case in [
        source.replace("impl TenantCacheInfrastructure", "impl OtherCache"),
        source.replace("struct CachedTenantContext;", "struct OtherContext;"),
        source.replace("use crate::context::", "use unrelated::context::"),
        source.replace(
            "async fn get_or_load_with_coalescing",
            "#[cfg(test)] async fn get_or_load_with_coalescing",
        ),
        source.replace("get_or_load_with_coalescing(", "other_method("),
        source.replace(
            "self.cache_service.load_enveloped_or_fill(",
            "self.other_service.load_enveloped_or_fill(",
        ),
        source.replace(
            "self.cache_service.load_enveloped_or_fill(",
            "self.cache_service.other_load(",
        ),
    ] {
        assert!(observations(OWNER, &case).is_empty(), "{case}");
    }
    for case in [
        source.replace(
            "let cached = CachedTenantContext::from(context);",
            "let cached = CachedTenantContext::from(other);",
        ),
        source.replace(
            "let generated_at = now()?;",
            "let cached = checked_payload()?;\n                let generated_at = now()?;",
        ),
        source.replace("generated_at, cached)", "generated_at, other)"),
    ] {
        let found = observations(OWNER, &case);
        assert_eq!(found.len(), 1, "{case}");
        assert!(!found.contains(&9), "{case}");
    }
    for case in [
        source.replace("Ok(TenantContext::from(result.value))", "Ok(TenantContext::from(other.value))"),
        source.replace("Ok(TenantContext::from(result.value))", "validate_loaded_tenant_context(&TenantContext::from(result.value.clone()), identifier)?;\n        Ok(TenantContext::from(result.value))"),
        source.replace("Ok(TenantContext::from(result.value))", "let result = checked_result()?;\n        Ok(TenantContext::from(result.value))"),
    ] {
        assert_eq!(observations(OWNER, &case), [9], "{case}");
    }
    assert!(observations("src/middleware/tenant.rs", source).is_empty());
    assert!(observations("tests/apps/server/src/middleware/tenant.rs", source).is_empty());
}

#[test]
fn channel_auth_fact_tenant_binding_checks_both_admission_sources() {
    const OWNER: &str = "apps/server/src/middleware/channel.rs";
    const RULE: &str = "P-CHANNEL-AUTH-FACT-TENANT-BINDING";
    let guard = r#"    if extensions.get::<AuthContextExtension>().is_some_and(|auth| auth.0.tenant_id != tenant_id) {
        return Err(StatusCode::FORBIDDEN);
    }
"#;
    let admitted = r#"    let oauth_app_id = match extensions.get::<crate::extractors::auth::HttpUserAdmission>() {
        Some(crate::extractors::auth::HttpUserAdmission::Authenticated { user, tenant_context_id, .. }) => {
            if *tenant_context_id != Some(tenant_id) || user.user.tenant_id != tenant_id {
                return Err(StatusCode::FORBIDDEN);
            }
            user.oauth_app_id()
        }
        _ => None,
    };
"#;
    let old = r#"    let oauth_app_id = extensions.get::<crate::extractors::auth::HttpUserAdmission>()
        .and_then(|admission| admission.current_user())
        .and_then(|user| user.oauth_app_id());
"#;
    let src = |guard: &str, app: &str| {
        format!(
            "fn build_request_facts(tenant_id: Uuid, headers: &Headers, query: Query, peer_ip: Ip, settings: &Settings, extensions: &Extensions) -> Result<Facts> {{\n{guard}{app}    build_request_facts_for_context(tenant_id, headers, query, peer_ip, settings, oauth_app_id, locales)\n}}"
        )
    };
    let findings = |path: &str, text: &str| {
        rustok_doctor::scan_source(Path::new(path), text)
            .into_iter()
            .filter(|finding| finding.pattern_id == RULE)
            .map(|finding| finding.rule_name.to_string())
            .collect::<Vec<_>>()
    };
    let auth = "Channel Auth Context Tenant Binding Missing";
    let user = "Channel OAuth Admission Tenant Binding Incomplete";
    assert!(findings(OWNER, &src(guard, admitted)).is_empty());
    let legacy = findings(OWNER, &src("", old));
    assert_eq!(legacy.len(), 2);
    assert!(legacy.iter().any(|name| name == auth));
    assert!(legacy.iter().any(|name| name == user));
    assert_eq!(findings(OWNER, &src(guard, old)), [user]);
    assert_eq!(findings(OWNER, &src("", admitted)), [auth]);
    for missing in [
        admitted.replace("*tenant_context_id != Some(tenant_id) || ", ""),
        admitted.replace(" || user.user.tenant_id != tenant_id", ""),
        admitted.replace("            if *tenant_context_id != Some(tenant_id) || user.user.tenant_id != tenant_id {\n                return Err(StatusCode::FORBIDDEN);\n            }\n", ""),
    ] {
        assert_eq!(findings(OWNER, &src(guard, &missing)), [user]);
    }
    let reversed = admitted.replace(
        "if *tenant_context_id != Some(tenant_id) || user.user.tenant_id != tenant_id",
        "if tenant_id != user.user.tenant_id || Some(tenant_id) != *tenant_context_id",
    );
    assert!(findings(OWNER, &src(guard, &reversed)).is_empty());
    for alternative in [
        src("    bind_authority(tenant_id, extensions)?;\n", old),
        src(
            guard,
            &admitted.replace(
                "*tenant_context_id != Some(tenant_id) || user.user.tenant_id != tenant_id",
                "foreign_identity(user, tenant_context_id, tenant_id)",
            ),
        ),
        src("", old).replace(
            "build_request_facts_for_context(tenant_id,",
            "build_request_facts_for_context(other_tenant,",
        ),
        src("", old).replace(
            "settings, oauth_app_id, locales",
            "settings, other_app, locales",
        ),
        src("", old).replace(
            "crate::extractors::auth::HttpUserAdmission",
            "other::HttpUserAdmission",
        ),
        src("", old).replace("fn build_request_facts(", "fn unrelated_facts("),
        src("", old).replace(
            "fn build_request_facts(",
            "#[cfg(test)] fn build_request_facts(",
        ),
    ] {
        assert!(findings(OWNER, &alternative).is_empty(), "{alternative}");
    }
    assert!(findings("src/middleware/channel.rs", &src("", old)).is_empty());
    assert!(findings("tests/apps/server/src/middleware/channel.rs", &src("", old)).is_empty());
}

#[test]
fn secret_debug_owner_review_targets_raw_configuration_fields() {
    let source = r#"#[derive(Clone, Debug)]
struct SmtpSettings { username: String, password: std::string::String }
#[derive(Debug)]
struct SearchSettings { url: String, api_key: Option<String> }
struct RegistryRemoteExecutorSettings { shared_token: Option<String> }
impl std::fmt::Debug for RegistryRemoteExecutorSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("RegistryRemoteExecutorSettings")
            .field("present", &self.shared_token)
            .finish()
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-DEBUG-CONFIG-SECRET-REDACTION")
            .collect::<Vec<_>>()
    };
    let path = "apps/server/src/common/settings.rs";
    let findings = selected(path, source);
    assert_eq!(
        findings.iter().map(|f| f.line).collect::<Vec<_>>(),
        [1, 3, 9]
    );
    assert!(findings.iter().all(|f| {
        f.confidence == rustok_doctor::Confidence::Heuristic
            && f.evidence == rustok_doctor::Evidence::Ast
    }));
    assert!(selected("src/settings.rs", source).is_empty());

    for clean in [
        r#"#[derive(Debug)] struct SmtpSettings { password: SecretString }"#,
        r#"#[derive(other::Debug)] struct SmtpSettings { password: String }"#,
        r#"#[derive(Debug)] struct OtherSettings { password: String }"#,
        r#"mod other { #[derive(Debug)] struct SmtpSettings { password: String } }"#,
        r#"#[cfg(test)] #[derive(Debug)] struct SmtpSettings { password: String }"#,
        r#"#[derive(Debug)] struct SmtpSettings { #[cfg(test)] password: String }"#,
        r#"#[derive(Debug)] struct SmtpSettings { password: bool }"#,
        r#"struct SmtpSettings { password: String }
impl std::fmt::Debug for SmtpSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpSettings").field("password_configured", &!self.password.is_empty()).finish()
    }
}"#,
        r#"struct SmtpSettings { password: String }
impl OtherDebug for SmtpSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpSettings").field("password", &self.password).finish()
    }
}"#,
        r#"struct SmtpSettings { password: String }
impl std::fmt::Debug for SmtpSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        other.debug_struct("SmtpSettings").field("password", &self.password).finish()
    }
}"#,
    ] {
        assert!(selected(path, clean).is_empty(), "{clean}");
    }

    let host = r#"#[derive(Debug)] struct HostConfig { settings: serde_json::Value }
#[derive(Debug)] struct DatabaseConfig { uri: String }
#[derive(Debug)] struct JwtConfig { mac_root: String }
#[derive(Debug)] struct AuthConfig { jwt: JwtConfig }
"#;
    assert_eq!(selected("apps/server/src/host.rs", host).len(), 3);
    let cache = r#"#[derive(Debug)] struct CacheDeploymentSettings { redis_url: std::option::Option<std::string::String> }"#;
    assert_eq!(
        selected("crates/modules/rustok-cache/src/settings.rs", cache).len(),
        1
    );
    assert!(selected(path, cache).is_empty());
}

#[test]
fn secret_debug_extended_owner_review_checks_raw_collections_and_credentials() {
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-DEBUG-CONFIG-SECRET-REDACTION")
            .collect::<Vec<_>>()
    };
    let iggy = "crates/modules/rustok-iggy/src/config.rs";
    let source = r#"#[derive(Debug)] struct BundledConfig { arguments: Vec<String>, environment: std::collections::BTreeMap<String, String> }
struct ExternalConfig { addresses: std::vec::Vec<String>, password: String }
impl std::fmt::Debug for ExternalConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalConfig")
            .field("addresses_configured", &self.addresses)
            .field("password_configured", &!self.password.is_empty())
            .finish()
    }
}
#[derive(Debug)] struct IggyConfig { bundled: BundledConfig, external: ExternalConfig }
"#;
    assert_eq!(
        selected(iggy, source)
            .iter()
            .map(|f| f.line)
            .collect::<Vec<_>>(),
        [1, 6]
    );
    assert!(selected("src/config.rs", source).is_empty());
    let clean = r#"#[derive(Debug)] struct BundledConfig { arguments: Vec<SecretString>, environment: BTreeMap<String, SecretString> }
#[derive(Debug)] struct ExternalConfig { addresses: Vec<RedactedAddress>, password: SecretString }
"#;
    assert!(selected(iggy, clean).is_empty());

    let connector = "crates/modules/rustok-iggy-connector/src/lib.rs";
    let source = r#"#[derive(Debug)] struct BundledConnectorConfig { environment: BTreeMap<String, String> }
#[derive(Debug)] struct ExternalConnectorConfig { addresses: Vec<String> }
#[derive(Debug)] struct SubscriberMessageMetadata { ack_token: Option<String> }
#[derive(Debug)] enum ConnectorAckToken { IggySdk { consumer_id: String }, Simulated { stream: String } }
"#;
    assert_eq!(selected(connector, source).len(), 4);
    let current = r#"enum ConnectorAckToken { IggySdk { delivery_nonce: uuid::Uuid }, Simulated { stream: String } }
impl std::fmt::Debug for ConnectorAckToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IggySdk { delivery_nonce: nonce } => f.debug_struct("ConnectorAckToken::IggySdk")
                .field("nonce_configured", nonce)
                .finish(),
            Self::Simulated { stream } => f.debug_struct("ConnectorAckToken::Simulated").field("stream", stream).finish(),
        }
    }
}
"#;
    let hits = selected(connector, current);
    assert_eq!(hits.iter().map(|f| f.line).collect::<Vec<_>>(), [6]);
    assert!(selected("src/lib.rs", current).is_empty());
    for clean in [
        current.replace(".field(\"nonce_configured\", nonce)", ".field(\"nonce_configured\", &true)"),
        current.replace("Self::IggySdk { delivery_nonce: nonce } =>", "Self::IggySdk { delivery_nonce: nonce } if condition =>"),
        r#"#[derive(Debug)] enum ConnectorAckToken { IggySdk { delivery_nonce: Opaque }, Simulated { consumer_id: String } }"#.to_string(),
    ] {
        assert!(selected(connector, &clean).is_empty(), "{clean}");
    }

    let storage = "crates/utils/rustok-storage/src/runtime.rs";
    let s3 = r#"struct S3StorageConfig { endpoint_url: Option<String>, public_base_url: Option<String>, bucket: String }
impl fmt::Debug for S3StorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3StorageConfig").field("endpoint_url", &self.endpoint_url)
            .field("public_base_url", &self.public_base_url)
            .field("bucket", &self.bucket)
            .finish()
    }
}"#;
    assert_eq!(
        selected(storage, s3)
            .iter()
            .map(|f| f.line)
            .collect::<Vec<_>>(),
        [4, 5]
    );

    let graphql = "crates/modules/rustok-auth/src/graphql/auth_types.rs";
    let credentials = r#"#[derive(Debug)] struct SignInInput { email: String, password: String }
#[derive(Debug)] struct ForgotPasswordInput { email: String }
#[derive(Debug)] struct UpdateProfileInput { name: Option<String> }
#[derive(Debug)] struct SignUpInput { password: SecretString }
"#;
    assert_eq!(
        selected(graphql, credentials)
            .iter()
            .map(|f| f.line)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        selected(
            "crates/modules/rustok-auth/src/bootstrap.rs",
            "#[derive(Debug)] struct AuthUserBootstrapRequest { email: String, password: String }"
        )
        .len(),
        1
    );
    let rest = "crates/modules/rustok-auth/src/rest.rs";
    let oauth = r#"struct TokenRequest { redirect_uri: Option<String>, client_secret: Option<String>, grant_type: String }
impl std::fmt::Debug for TokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenRequest").field("redirect_uri", &self.redirect_uri)
            .field("client_secret", &self.client_secret.as_ref().map(|_| "<redacted>"))
            .field("grant_type", &self.grant_type).finish()
    }
}
#[derive(Debug)] struct AuthorizeRequest { code_challenge: String }
"#;
    assert_eq!(
        selected(rest, oauth)
            .iter()
            .map(|f| f.line)
            .collect::<Vec<_>>(),
        [4, 9]
    );
    let shadowed = r#"struct TokenRequest { redirect_uri: Option<String> }
impl std::fmt::Debug for TokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let f = other_builder;
        f.debug_struct("TokenRequest").field("redirect_uri", &self.redirect_uri).finish()
    }
}"#;
    assert!(selected(rest, shadowed).is_empty());
}

#[test]
fn secret_debug_security_policy_checks_each_credential_owner_boundary() {
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-DEBUG-CONFIG-SECRET-REDACTION")
            .collect::<Vec<_>>()
    };
    for (file, owner) in [
        ("domain/mod.rs", "SecurityPolicy"),
        ("dto/mod.rs", "UpdateSecurityPolicyInput"),
        ("entities/policy.rs", "Model"),
    ] {
        let path = format!("crates/modules/rustok-security/src/{file}");
        let derived = format!(
            "#[derive(Clone, Debug)] struct {owner} {{ captcha_site_key: Option<String>, captcha_secret_key: Option<String> }}"
        );
        let findings = selected(&path, &derived);
        assert_eq!(findings.len(), 1, "{file}");
        assert_eq!(findings[0].line, 1);
        assert!(findings[0].rule_name.contains("Derived Debug"));
        assert!(selected("src/unrelated.rs", &derived).is_empty());
        let manual = format!(
            r#"struct {owner} {{ captcha_site_key: Option<String>, captcha_secret_key: Option<String> }}
impl std::fmt::Debug for {owner} {{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {{
        f.debug_struct("{owner}")
            .field("captcha_site_key", &self.captcha_site_key)
            .field("secret_configured", &self.captcha_secret_key)
            .finish()
    }}
}}
"#
        );
        let findings = selected(&path, &manual);
        assert_eq!(findings.len(), 1, "{file}");
        assert_eq!(findings[0].line, 6);
        for clean in [
            derived.replace(
                "captcha_secret_key: Option<String>",
                "captcha_secret_key: SecretString",
            ),
            derived.replace(
                "captcha_secret_key: Option<String>",
                "secret_configured: bool",
            ),
            derived.replace(
                "captcha_secret_key: Option<String>",
                "#[cfg(test)] captcha_secret_key: Option<String>",
            ),
            derived.replace(owner, "OtherPolicy"),
            manual.replace(
                "&self.captcha_secret_key)",
                "&self.captcha_secret_key.is_some())",
            ),
        ] {
            assert!(selected(&path, &clean).is_empty(), "{file}: {clean}");
        }
    }
    assert!(
        selected(
            "crates/modules/rustok-security/src/entities/log.rs",
            "#[derive(Debug)] struct Model { captcha_secret_key: Option<String> }"
        )
        .is_empty()
    );
}

#[test]
fn auth_crypto_owner_review_targets_rehash_dimensions_and_rng_failure() {
    let path = Path::new("crates/modules/rustok-auth/src/credentials.rs");
    let old = r#"pub fn password_hash_needs_rehash(password_hash: &str) -> bool {
    let Some((parsed, params)) = parse_bounded_password_hash(password_hash) else { return true; };
    if parsed.algorithm.as_str() != "argon2id" { return true; }
    if parsed.version != Some(0x13) { return true; }
    params.m_cost() < Params::DEFAULT_M_COST
        || params.t_cost() < Params::DEFAULT_T_COST
        || params.p_cost() < Params::DEFAULT_P_COST
}
"#;
    let digest =
        "        || params.output_len().is_none_or(|len| len < Params::DEFAULT_OUTPUT_LEN)\n";
    let salt = "        || parsed.salt.as_ref().is_none_or(|salt| salt.len() < Salt::RECOMMENDED_LENGTH)\n";
    let check = |source: &str| {
        rustok_doctor::scan_source(path, source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-AUTH-PHC-REHASH-DIMENSIONS")
            .collect::<Vec<_>>()
    };
    let with = |extra: &str| format!("{}{extra}}}\n", old.strip_suffix("}\n").unwrap());
    let both = check(old);
    assert_eq!(both.len(), 1);
    assert!(both[0].rule_name.contains("Salt And Digest"));
    let missing_salt = check(&with(digest));
    assert_eq!(missing_salt.len(), 1);
    assert!(missing_salt[0].rule_name.contains("Omits Salt"));
    let missing_digest = check(&with(salt));
    assert_eq!(missing_digest.len(), 1);
    assert!(missing_digest[0].rule_name.contains("Omits Digest"));
    assert!(check(&with(&format!("{digest}{salt}"))).is_empty());
    assert!(check(&with("        || owner_checks(&parsed, &params)\n")).is_empty());
    assert!(
        check(&old.replace(
            "    params.m_cost()",
            "    if alternate_check() { return true; }\n    params.m_cost()"
        ))
        .is_empty()
    );
    assert!(check(&old.replace("return true; }", "return false; }")).is_empty());
    assert!(
        rustok_doctor::scan_source(Path::new("src/credentials.rs"), old)
            .iter()
            .all(|f| f.pattern_id != "P-AUTH-PHC-REHASH-DIMENSIONS")
    );
    assert!(
        both.iter()
            .chain(&missing_salt)
            .chain(&missing_digest)
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic
                && f.evidence == rustok_doctor::Evidence::Ast)
    );

    let rng = r#"use rand_core::{OsRng, RngCore};
pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}
"#;
    let selected = |source: &str| {
        rustok_doctor::scan_source(path, source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-AUTH-REFRESH-RNG-FAILURE")
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(rng).len(), 1);
    assert_eq!(
        selected(&rng.replace("OsRng.fill_bytes", "rand_core::OsRng.fill_bytes")).len(),
        1
    );
    assert!(
        selected(&rng.replace("rand_core::{OsRng, RngCore}", "other::{OsRng, RngCore}")).is_empty()
    );
    assert!(selected(&rng.replace("OsRng.fill_bytes(&mut bytes);", "OsRng.try_fill_bytes(&mut bytes).map_err(|_| AuthError::RefreshTokenGenerationFailed)?;")).is_empty());
    assert!(selected(&rng.replace("generate_refresh_token", "test_rng")).is_empty());
    assert!(selected(&rng.replace("[0u8; 32]", "[0u8; 16]")).is_empty());
}

#[test]
fn remote_credential_file_reads_reuse_full_stream_budget_rule() {
    let path = "crates/utils/rustok-secrets/src/remote.rs";
    let source = r#"impl VaultResolver {
    async fn token(&self) -> Result<SecretString> {
        match &self.auth {
            VaultAuth::Token(token) => Ok(token.clone()),
            VaultAuth::Kubernetes { role, auth_mount, service_account_token_path } => {
                let jwt = tokio::fs::read_to_string(service_account_token_path).await.map_err(vault_error)?; // report
                login(jwt).await
            }
        }
    }
}
impl KubernetesSecretResolver {
    async fn in_cluster_async(namespace: String) -> Result<Self> {
        let ca = tokio::fs::read("/var/run/secrets/kubernetes.io/serviceaccount/ca.crt").await.map_err(kubernetes_error)?; // report
        Self::from_ca_bytes(namespace, &ca)
    }
    fn in_cluster(namespace: String) -> Result<Self> {
        let ca = {
            use std::io::Read;
            let mut file = std::fs::File::open("/var/run/secrets/kubernetes.io/serviceaccount/ca.crt").map_err(kubernetes_error)?;
            let mut buffer = Vec::new();
            file.read_to_end(&mut buffer).map_err(kubernetes_error)?; // report
            buffer
        };
        Self::from_ca_bytes(namespace, &ca)
    }
}
impl SecretResolver for KubernetesSecretResolver {
    async fn resolve(&self, key: &str) -> Result<SecretString> {
        let token = tokio::fs::read_to_string(&self.token_path).await.map_err(kubernetes_error)?; // report
        fetch(key, token).await
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .collect::<Vec<_>>()
    };
    let findings = selected(path, source);
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// report").then_some(index + 1))
        .collect();
    let mut observed: Vec<_> = findings.iter().map(|f| f.line).collect();
    observed.sort_unstable();
    assert_eq!(observed, expected);
    assert!(
        findings
            .iter()
            .all(|f| f.rule_name.contains("Workload Credential"))
    );
    assert!(selected("src/remote.rs", source).is_empty());
    for (old, new) in [
        (
            "tokio::fs::read_to_string(service_account_token_path)",
            "bounded_token(service_account_token_path)",
        ),
        (
            "tokio::fs::read_to_string(&self.token_path)",
            "bounded_token(&self.token_path)",
        ),
        (
            "tokio::fs::read(\"/var/run/secrets/kubernetes.io/serviceaccount/ca.crt\")",
            "bounded_ca()",
        ),
        (
            "file.read_to_end(&mut buffer)",
            "file.take(MAX_BYTES + 1).read_to_end(&mut buffer)",
        ),
        ("VaultAuth::Kubernetes", "OtherAuth::Kubernetes"),
        ("async fn token", "#[cfg(test)] async fn token"),
        ("impl SecretResolver for", "impl OtherResolver for"),
        (
            "std::fs::File::open(\"/var/run/secrets/kubernetes.io/serviceaccount/ca.crt\")",
            "other::File::open(ca_path)",
        ),
    ] {
        let result = selected(path, &source.replace(old, new));
        assert_eq!(result.len(), 3, "{old} -> {new}");
    }
    assert_eq!(
        selected(
            path,
            &source.replace("KubernetesSecretResolver", "OtherResolver")
        )
        .len(),
        1
    );
}

#[test]
fn mounted_secret_read_boundary_owner_review_checks_path_and_byte_limits() {
    let path = "crates/utils/rustok-secrets/src/lib.rs";
    let legacy = r#"impl SecretResolver for MountedFileResolver {
    async fn resolve(&self, key: &str) -> Result<SecretString, SecretError> {
        let path = self.root.join(key);
        let root = self.root.canonicalize().map_err(error)?;
        let path = path.canonicalize().map_err(error)?;
        if !path.starts_with(&root) { return Err(error); }
        let value = tokio::fs::read_to_string(path).await.map_err(error)?;
        Ok(SecretString::from(value))
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-MOUNTED-SECRET-READ-BOUNDARY")
            .collect::<Vec<_>>()
    };
    let hits = selected(path, legacy);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 7);
    assert!(hits[0].rule_name.contains("Reopened By Path"));
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(hits[0].evidence, rustok_doctor::Evidence::Ast);
    assert!(selected("src/lib.rs", legacy).is_empty());
    for clean in [
        legacy.replace("MountedFileResolver", "OtherResolver"),
        legacy.replace("return Err(error);", "record_error();"),
        legacy.replace("let value =", "let path = different_path; let value ="),
        legacy.replace("tokio::fs::read_to_string(path)", "owner_safe_read(path)"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }

    let current = r#"fn read_mounted_secret(root: &Path, key: &str) -> Result<SecretString, SecretError> {
    let path = root.join(key);
    let root = root.canonicalize().map_err(error)?;
    let path = path.canonicalize().map_err(error)?;
    let relative = path.strip_prefix(&root).map_err(error)?;
    let metadata = path.metadata().map_err(error)?;
    if !metadata.is_file() || metadata.len() > MAX_MOUNTED_SECRET_BYTES { return Err(error); }
    let file = open_mounted_secret(&root, relative).map_err(error)?;
    let metadata = file.metadata().map_err(error)?;
    if !metadata.is_file() || metadata.len() > MAX_MOUNTED_SECRET_BYTES { return Err(error); }
    let mut value = String::new();
    file.take(MAX_MOUNTED_SECRET_BYTES + 1).read_to_string(&mut value).map_err(error)?;
    if value.len() as u64 > MAX_MOUNTED_SECRET_BYTES { return Err(error); }
    Ok(SecretString::from(value))
}
"#;
    assert!(selected(path, current).is_empty());
    let reopened = current.replace(
        "open_mounted_secret(&root, relative)",
        "std::fs::File::open(path)",
    );
    let hits = selected(path, &reopened);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].rule_name.contains("Reopened By Path"));
    let unbounded = current.replace("file.take(MAX_MOUNTED_SECRET_BYTES + 1)", "file");
    let hits = selected(path, &unbounded);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].rule_name.contains("Without Byte Budget"));
    let truncating = current.replace("MAX_MOUNTED_SECRET_BYTES + 1", "MAX_MOUNTED_SECRET_BYTES");
    let hits = selected(path, &truncating);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].rule_name.contains("Cannot Detect Oversize"));
    let other_file = unbounded.replace(
        "let mut value",
        "let file = independent_reader; let mut value",
    );
    assert!(selected(path, &other_file).is_empty());
    let unknown_bound = current.replace("MAX_MOUNTED_SECRET_BYTES + 1", "owner_read_budget");
    assert!(selected(path, &unknown_bound).is_empty());
}

#[test]
fn artifact_http_direct_client_owner_review_checks_both_policy_dimensions() {
    let path = "crates/modules/rustok-modules/src/capability_http.rs";
    let legacy = r#"use reqwest::{Client, Method};
impl ArtifactHttpCapabilityBroker {
    fn with_timeout_and_limit(timeout: Duration, limit: usize) -> SandboxResult<Self> {
        let client = Client::builder().timeout(timeout)
            .redirect(reqwest::redirect::Policy::none()).build().map_err(error)?;
        Ok(Self { client })
    }
}
impl CapabilityBroker for ArtifactHttpCapabilityBroker {
    async fn invoke(&self) -> SandboxResult<()> {
        let client = match resolve_public_target().await? {
            Some((host, addr)) => Client::builder().timeout(self.timeout)
                .redirect(reqwest::redirect::Policy::none()).resolve(&host, addr).build().map_err(error)?,
            None => self.client.clone(),
        };
        Ok(())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-ARTIFACT-HTTP-DIRECT-CLIENT")
            .collect::<Vec<_>>()
    };
    let hits = selected(path, legacy);
    assert_eq!(hits.iter().map(|f| f.line).collect::<Vec<_>>(), [4, 12]);
    assert!(
        hits.iter()
            .all(|f| f.rule_name == "Artifact HTTP Client Allows Proxies"
                && f.confidence == rustok_doctor::Confidence::Heuristic
                && f.evidence == rustok_doctor::Evidence::Ast)
    );
    assert!(selected("src/capability_http.rs", legacy).is_empty());
    assert!(
        selected(
            path,
            &legacy.replace("ArtifactHttpCapabilityBroker", "OtherBroker")
        )
        .is_empty()
    );
    assert!(
        selected(
            path,
            &legacy.replace("reqwest::{Client, Method}", "other::{Client, Method}")
        )
        .is_empty()
    );
    let helper = r#"use reqwest::Client;
fn restricted_http_client_builder(timeout: Duration) -> reqwest::ClientBuilder {
    Client::builder().timeout(timeout).redirect(reqwest::redirect::Policy::none()).no_proxy()
}
"#;
    assert!(selected(path, helper).is_empty());
    let missing_proxy = selected(path, &helper.replace(".no_proxy()", ""));
    assert_eq!(missing_proxy.len(), 1);
    assert!(missing_proxy[0].rule_name.ends_with("Allows Proxies"));
    let missing_redirect = selected(
        path,
        &helper.replace(".redirect(reqwest::redirect::Policy::none())", ""),
    );
    assert_eq!(missing_redirect.len(), 1);
    assert!(missing_redirect[0].rule_name.ends_with("Allows Redirects"));
    let both = selected(
        path,
        &helper.replace(
            ".redirect(reqwest::redirect::Policy::none()).no_proxy()",
            "",
        ),
    );
    assert_eq!(both.len(), 1);
    assert!(both[0].rule_name.ends_with("Allows Proxies And Redirects"));
    assert_eq!(
        selected(
            path,
            &helper.replace("Policy::none()", "Policy::limited(2)")
        )
        .len(),
        1
    );
    assert_eq!(
        selected(
            path,
            &helper.replace(".no_proxy()", ".no_proxy().proxy(proxy)")
        )
        .len(),
        1
    );
    assert!(
        selected(
            path,
            &helper.replace(".no_proxy()", ".proxy(proxy).no_proxy()")
        )
        .is_empty()
    );
    for unknown in [
        helper.replace("Policy::none()", "Policy::custom(policy)"),
        helper.replace("Policy::none()", "Policy::limited(0)"),
        helper.replace(".no_proxy()", ".other_builder_policy()"),
        helper.replace("Client::builder()", "alternate_builder()"),
        helper.replace(
            "    Client::builder()",
            "    #[cfg(unix)] Client::builder()",
        ),
    ] {
        assert!(selected(path, &unknown).is_empty(), "{unknown}");
    }
    let override_consumer = legacy.replace(
        "Client::builder().timeout(self.timeout)",
        "restricted_http_client_builder(self.timeout).proxy(proxy)",
    );
    assert_eq!(
        selected(
            path,
            &format!(
                "{helper}{}",
                override_consumer.replace("use reqwest::{Client, Method};", "")
            )
        )
        .len(),
        2
    );
}

#[test]
fn oauth_registered_callback_policy_owner_review_checks_membership_at_authority_boundaries() {
    let controller = "apps/server/src/controllers/oauth.rs";
    let issue = "apps/server/src/services/oauth_app.rs";
    let token = "apps/server/src/services/oauth_token_service.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-OAUTH-REGISTERED-CALLBACK-POLICY")
            .collect::<Vec<_>>()
    };
    let authorize = r#"async fn validate_authorize_request() -> Result<()> {
    if !app.redirect_uris_list().contains(&redirect_uri) { return Err(error()); }
    Ok(())
}"#;
    let hits = select(controller, authorize);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 2);
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(hits[0].evidence, rustok_doctor::Evidence::Ast);
    let issuance = format!(
        "impl OAuthAppService {{ {} }}",
        authorize.replace("validate_authorize_request", "generate_authorization_code")
    );
    assert_eq!(select(issue, &issuance).len(), 1);
    let initial = authorize
        .replace("validate_authorize_request", "validate_authorization_code")
        .replace("&redirect_uri", "&code.redirect_uri");
    let commit = initial
        .replace(
            "validate_authorization_code",
            "commit_authorization_code_exchange",
        )
        .replace("app.redirect_uris_list", "current_app.redirect_uris_list");
    assert_eq!(select(token, &format!("{initial}\n{commit}")).len(), 2);
    let fixed = authorize.replace(
        "app.redirect_uris_list().contains(&redirect_uri)",
        "registered_redirect_is_allowed(&app, &redirect_uri)",
    );
    assert!(select(controller, &fixed).is_empty());
    let redundant = authorize.replace("    Ok(())", "    if !registered_redirect_is_allowed(&app, &redirect_uri) { return Err(error()); }\n    Ok(())");
    assert!(select(controller, &redundant).is_empty());
    for unknown in [
        authorize.replace("validate_authorize_request", "different_method"),
        authorize.replace("return Err(error());", "observe();"),
        authorize.replace("contains(&redirect_uri)", "contains(&other_uri)"),
        authorize.replace("app.redirect_uris_list()", "other.redirect_uris_list()"),
        authorize.replace("    if", "    #[cfg(unix)] if"),
    ] {
        assert!(select(controller, &unknown).is_empty(), "{unknown}");
    }
    assert!(select("src/controllers/oauth.rs", authorize).is_empty());
}

#[test]
fn remote_secret_url_construction_owner_review_checks_three_historical_templates() {
    let path = "crates/utils/rustok-secrets/src/remote.rs";
    let source = r#"impl VaultResolver {
    async fn token(&self) {
        let response = self.client.post(format!("{}/v1/auth/{}/login", self.endpoint, auth_mount.trim_matches('/'))).send().await;
    }
}
impl SecretResolver for VaultResolver {
    async fn resolve(&self, key: &str) {
        let request = self.client.get(format!("{}/v1/{}/data/{}", self.endpoint, self.kv_mount.trim_matches('/'), path.trim_matches('/')));
    }
}
impl SecretResolver for KubernetesSecretResolver {
    async fn resolve(&self, key: &str) {
        let response = self.client.get(format!("{}/api/v1/namespaces/{}/secrets/{}", self.api_server, self.namespace, name)).send().await;
    }
}
"#;
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-REMOTE-SECRET-URL-CONSTRUCTION")
            .collect::<Vec<_>>()
    };
    let hits = select(path, source);
    assert_eq!(hits.iter().map(|f| f.line).collect::<Vec<_>>(), [3, 8, 13]);
    assert!(
        hits.iter()
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic
                && f.evidence == rustok_doctor::Evidence::Ast)
    );
    let fixed = source.replace("format!(\"{}/v1/auth/{}/login\", self.endpoint, auth_mount.trim_matches('/'))", "url")
        .replace("format!(\"{}/v1/{}/data/{}\", self.endpoint, self.kv_mount.trim_matches('/'), path.trim_matches('/'))", "url")
        .replace("format!(\"{}/api/v1/namespaces/{}/secrets/{}\", self.api_server, self.namespace, name)", "url");
    assert!(select(path, &fixed).is_empty());
    assert!(select("src/remote.rs", source).is_empty());
    assert!(select(path, &source.replace("self.client", "other_client")).is_empty());
    assert!(
        select(
            path,
            &source
                .replace("impl SecretResolver", "impl OtherResolver")
                .replace("fn token", "fn other")
        )
        .is_empty()
    );
    assert!(select(path, &source.replace("format!", "unknown_format!")).is_empty());
    assert!(
        select(
            path,
            &source
                .replace("let response", "#[cfg(unix)] let response")
                .replace("let request", "#[cfg(unix)] let request")
        )
        .is_empty()
    );
}

#[test]
fn owner_http_stored_response_review_reuses_the_whole_body_rule() {
    let stripe = "crates/modules/rustok-payment/src/stripe_provider.rs";
    let artifact = "crates/modules/rustok-modules/src/capability_http.rs";
    let workflow = "crates/modules/rustok-automation/src/steps/http.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-FULL-BODY-BUFFER")
            .collect::<Vec<_>>()
    };
    let direct = r#"impl StripePaymentProvider {
    async fn post_form<T>(&self) -> PaymentResult<T> {
        let mut request = self.client.post(url).bearer_auth(token).form(form);
        if let Some(key) = key { request = request.header("Idempotency-Key", key); }
        let response = request.send().await.map_err(error)?;
        let status = response.status();
        if !status.is_success() { return Err(error()); }
        response.json::<T>().await.map_err(error)
    }
}"#;
    let hits = select(stripe, direct);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 8);
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert!(select("src/stripe_provider.rs", direct).is_empty());
    for replacement in [
        direct.replace("post_form", "other_method"),
        direct.replace(
            "self.client.post(url).bearer_auth(token).form(form)",
            "other_request()",
        ),
        direct.replace(
            "        response.json",
            "        let response = bounded(response);\n        response.json",
        ),
        direct.replace(
            "        response.json",
            "        inspect(&mut response);\n        response.json",
        ),
        direct.replace(
            "        response.json",
            "        observe!(response);\n        response.json",
        ),
        direct.replace(
            "response.json::<T>().await.map_err(error)",
            "read_bounded(response).await",
        ),
    ] {
        assert!(select(stripe, &replacement).is_empty(), "{replacement}");
    }

    let broker = r#"impl CapabilityBroker for ArtifactHttpCapabilityBroker {
    async fn invoke(&self) -> SandboxResult<()> {
        let mut request_builder = self.client.request(method, url).timeout(timeout);
        let response = request_builder.send().await.map_err(error)?;
        let status = response.status().as_u16();
        if response.content_length().is_some_and(|len| len > limit) {
            let length = response.content_length().unwrap_or_default();
            return Err(error(length));
        }
        for (key, value) in response.headers() { record(key, value); }
        let bytes = response.bytes().await.map_err(error)?;
        if bytes.len() > limit { return Err(error()); }
        Ok(())
    }
}"#;
    assert_eq!(select(artifact, broker).len(), 1);
    let execute = broker.replace("let response = request_builder.send().await.map_err(error)?;",
        "let request = request_builder.build().map_err(error)?;\n        let mut response = match client.execute(request).await { Ok(response) => response, Err(_) => return Err(error()) };");
    assert_eq!(select(artifact, &execute).len(), 1);
    let chunked = broker.replace("let bytes = response.bytes().await.map_err(error)?;",
        "let mut bytes = Vec::new();\n        while let Some(chunk) = response.chunk().await? { if bytes.len().saturating_add(chunk.len()) > limit { return Err(error()); } bytes.extend_from_slice(&chunk); }");
    assert!(select(artifact, &chunked).is_empty());
    let workflow_source = r#"impl WorkflowStep for HttpStep {
    async fn execute(&self) -> WorkflowResult<()> {
        let mut req = match method.as_str() {
            "GET" => self.client.get(url),
            "POST" => self.client.post(url),
            _ => { return Err(error()); }
        };
        let resp = req.send().await.map_err(error)?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        Ok(())
    }
}"#;
    assert_eq!(select(workflow, workflow_source).len(), 1);
    assert!(
        select(
            workflow,
            &workflow_source.replace(
                "resp.json().await.unwrap_or(Value::Null)",
                "bounded_json(resp).await?"
            )
        )
        .is_empty()
    );
}

#[test]
fn owner_http_captcha_response_reuses_whole_body_rule() {
    let path = "crates/modules/rustok-security/src/adapters/captcha.rs";
    let source = r#"#[cfg(feature = "captcha-http")]
pub mod http_adapters {
    struct TurnstileVerifier { client: reqwest::Client }
    impl CaptchaVerifierPort for TurnstileVerifier {
        async fn verify(&self, token: &str) -> Result<bool> {
            let response = self.client.post("https://provider.invalid/verify").form(&token).send().await.map_err(error)?;
            let body: VerificationApiResponse = response.json().await.map_err(error)?;
            Ok(body.success)
        }
    }
}"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-FULL-BODY-BUFFER")
            .collect::<Vec<_>>()
    };
    for owner in ["TurnstileVerifier", "RecaptchaVerifier"] {
        let provider = source.replace("TurnstileVerifier", owner);
        let findings = selected(path, &provider);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 7);
        assert!(findings[0].rule_name.contains("CAPTCHA"));
        assert_eq!(findings[0].evidence, rustok_doctor::Evidence::Ast);
        let header_only = provider.replace(
            "let body: VerificationApiResponse",
            "if response.content_length().is_some_and(|len| len > limit) { return Err(error()); }\n            let body: VerificationApiResponse",
        );
        assert_eq!(selected(path, &header_only).len(), 1);
        let status = provider.replace(
            "let body: VerificationApiResponse",
            "if !response.status().is_success() { return Err(error()); }\n            let body: VerificationApiResponse",
        );
        assert_eq!(selected(path, &status).len(), 1);
        assert!(selected("src/captcha.rs", &provider).is_empty());
        for clean in [
            provider.replace(
                "response.json().await.map_err(error)?",
                "bounded_json(response).await?",
            ),
            provider.replace(
                "response.json().await.map_err(error)?",
                "response.chunk().await.map_err(error)?",
            ),
            provider.replace("client: reqwest::Client", "client: BoundedClient"),
            provider.replace("self.client.post", "other.post"),
            provider.replace(
                "https://provider.invalid/verify",
                "http://provider.invalid/verify",
            ),
            provider.replace(".form(&token)", ""),
            provider.replace(
                "let body: VerificationApiResponse",
                "let response = bounded(response);\n            let body: VerificationApiResponse",
            ),
            provider.replace(
                "let body: VerificationApiResponse",
                "inspect(&response);\n            let body: VerificationApiResponse",
            ),
            provider.replace("CaptchaVerifierPort", "OtherVerifierPort"),
            provider.replace("fn verify", "fn other"),
            provider.replace("http_adapters", "unrelated"),
            provider.replace("#[cfg(feature = \"captcha-http\")]", "#[cfg(test)]"),
            provider.replace(
                "pub mod http_adapters {",
                "pub mod http_adapters { use other as reqwest;",
            ),
            format!("mod reqwest {{}}\n{provider}"),
        ] {
            assert!(selected(path, &clean).is_empty(), "{clean}");
        }
    }
}

#[test]
fn auth_credential_work_admission_owner_review_checks_dispatch_and_permit_lifetime() {
    let host = "apps/server/src/auth.rs";
    let owner = "crates/modules/rustok-auth/src/credentials.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-AUTH-CREDENTIAL-WORK-ADMISSION")
            .collect::<Vec<_>>()
    };
    let old = r#"pub async fn hash_password_async(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || hash_password(&password)).await.map_err(error)?
}
pub async fn verify_password_async(password: String, password_hash: String) -> Result<bool> {
    tokio::task::spawn_blocking(move || verify_password(&password, &password_hash)).await.map_err(error)?
}
pub async fn dummy_password_hash_async() -> Result<String> {
    if let Some(hash) = DUMMY_PASSWORD_HASH.get() { return Ok(hash.clone()); }
    tokio::task::spawn_blocking(dummy_password_hash).await.map_err(error)?
}
"#;
    let hits = select(host, old);
    assert_eq!(hits.iter().map(|f| f.line).collect::<Vec<_>>(), [2, 5, 9]);
    assert!(
        hits.iter()
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic
                && f.evidence == rustok_doctor::Evidence::Ast)
    );
    assert!(select("src/auth.rs", old).is_empty());
    assert!(
        select(
            host,
            &old.replace("tokio::task::spawn_blocking", "owner::bounded_dispatch")
        )
        .is_empty()
    );
    let current = r#"impl CredentialWorkBudget {
    async fn run<T, F>(&self, work: F) -> Result<T> {
        let permit = self.reserve().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        }).await.map_err(error)?
    }
}"#;
    assert!(select(owner, current).is_empty());
    for regression in [
        current.replace("let _permit = permit;", ""),
        current.replace("let _permit = permit;", "drop(permit);"),
        current.replace("let _permit = permit;", "let _ = permit;"),
        current.replace("let _permit = permit;", "let guard = permit; drop(guard);"),
        current
            .replace(
                "        tokio::task::spawn_blocking",
                "        drop(permit);\n        tokio::task::spawn_blocking",
            )
            .replace("let _permit = permit;", ""),
        current.replace(
            "move || {\n            let _permit = permit;\n            work()\n        }",
            "move || work()",
        ),
    ] {
        let hits = select(owner, &regression);
        assert_eq!(hits.len(), 1, "{regression}");
        assert!(hits[0].rule_name.contains("Slot Not Retained"));
    }
    assert!(select(owner, &current.replace("_permit", "_guard")).is_empty());
    assert!(
        select(
            owner,
            &current.replace("let _permit = permit;", "let guard = transfer(permit);")
        )
        .is_empty()
    );
    assert!(
        select(
            owner,
            &current
                .replace("CredentialWorkBudget", "OtherBudget")
                .replace("let _permit = permit;", "")
        )
        .is_empty()
    );
}

#[test]
fn oci_request_permit_reentry_owner_review_checks_empty_missing_branch() {
    let path = "crates/modules/rustok-modules/src/oci_transport.rs";
    let old = r#"struct OciResponse { response: reqwest::Response, _permit: tokio::sync::OwnedSemaphorePermit }
impl OciRegistryTransport {
    async fn push_blob(&self) -> Result<()> {
        let response = self.request(OciRequest { method: Method::HEAD }).await?;
        match response.response.status() {
            StatusCode::OK => return Ok(()),
            StatusCode::NOT_FOUND => {},
            _ => return Err(status_error(response, "check")),
        }
        let response = self.request(OciRequest { method: Method::POST }).await?;
        Ok(())
    }
}"#;
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-OCI-REQUEST-PERMIT-REENTRY")
            .collect::<Vec<_>>()
    };
    let hits = select(path, old);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 7);
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(
        select(path, &old.replace("NOT_FOUND => {}", "NOT_FOUND => ()")).len(),
        1
    );
    for clean in [
        old.replace("NOT_FOUND => {}", "NOT_FOUND => drop(response)"),
        old.replace("NOT_FOUND => {}", "NOT_FOUND => release(response)"),
        old.replace("Method::POST", "Method::GET"),
        old.replace("_permit: tokio::sync::OwnedSemaphorePermit", "_permit: OtherGuard"),
        old.replace("push_blob", "other_method"),
        old.replace("        let response = self.request(OciRequest { method: Method::POST }", "        drop(response);\n        let response = self.request(OciRequest { method: Method::POST }"),
    ] {
        assert!(select(path, &clean).is_empty(), "{clean}");
    }
    assert!(select("src/oci_transport.rs", old).is_empty());
}

#[test]
fn auth_credential_queue_deadline_owner_review_checks_exclusive_observation() {
    let path = "crates/modules/rustok-auth/src/credentials.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-AUTH-CREDENTIAL-QUEUE-DEADLINE")
            .collect::<Vec<_>>()
    };
    let old = r#"impl CredentialWorkBudget {
    async fn reserve(&self) -> Result<OwnedSemaphorePermit> {
        if let Ok(permit) = self.try_reserve() { return Ok(permit); }
        let _waiting = self.waiting.try_acquire().map_err(error)?;
        tokio::time::timeout(self.wait_timeout, Arc::clone(&self.running).acquire_owned())
            .await.map_err(error)?.map_err(error)
    }
}"#;
    let findings = select(path, old);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 5);
    assert_eq!(findings[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(findings[0].evidence, rustok_doctor::Evidence::Ast);
    assert!(select("src/credentials.rs", old).is_empty());
    assert!(select(path, &old.replace("self.running", "other.running")).is_empty());
    assert!(select(path, &old.replace("CredentialWorkBudget", "OtherBudget")).is_empty());
    let fixed = r#"impl CredentialWorkBudget {
    async fn reserve(&self) -> Result<OwnedSemaphorePermit> {
        if let Ok(permit) = self.try_reserve() { return Ok(permit); }
        let _waiting = self.waiting.try_acquire().map_err(error)?;
        let deadline = tokio::time::Instant::now() + self.wait_timeout;
        let permit = tokio::time::timeout_at(deadline, Arc::clone(&self.running).acquire_owned()).await.map_err(error)?.map_err(error)?;
        if tokio::time::Instant::now() >= deadline { return Err(AuthError::CredentialWorkUnavailable); }
        Ok(permit)
    }
}"#;
    assert!(select(path, fixed).is_empty());
    let missing = fixed.replace("        if tokio::time::Instant::now() >= deadline { return Err(AuthError::CredentialWorkUnavailable); }\n", "");
    assert_eq!(select(path, &missing).len(), 1);
    let late = select(
        path,
        &fixed.replace("now() >= deadline", "now() > deadline"),
    );
    assert_eq!(late.len(), 1);
    assert!(late[0].rule_name.contains("Exclusive Deadline"));
    assert_eq!(
        select(
            path,
            &fixed.replace(
                "tokio::time::Instant::now() >= deadline",
                "deadline < tokio::time::Instant::now()"
            )
        )
        .len(),
        1
    );
    assert!(
        select(
            path,
            &fixed.replace("now() >= deadline", "owner_rejects(deadline)")
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &fixed.replace("timeout_at(deadline", "timeout_at(other_deadline")
        )
        .is_empty()
    );
}

#[test]
fn media_image_response_admission_owner_review_checks_backing_bytes() {
    let path = "crates/modules/rustok-media/src/controllers/mod.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-MEDIA-IMAGE-RESPONSE-ADMISSION")
            .collect::<Vec<_>>()
    };
    let old = r#"pub async fn public_image() -> HttpResult<Response<Body>> {
    let image = read_public_image().await?;
    if unchanged { return Response::builder().status(StatusCode::NOT_MODIFIED).body(Body::empty()).map_err(error); }
    Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, image.mime_type)
        .body(Body::from(image.bytes)).map_err(error)
}"#;
    let findings = select(path, old);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 5);
    assert_eq!(findings[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(
        select(path, &old.replace("image.bytes)", "image.bytes.clone())")).len(),
        1
    );
    assert!(
        select(
            path,
            &old.replace(
                "Body::from(image.bytes)",
                "Body::from(admitted_image_bytes(image.bytes, permit))"
            )
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &old.replace("StatusCode::OK", "StatusCode::NOT_MODIFIED")
        )
        .is_empty()
    );
    assert!(select("src/controllers/mod.rs", old).is_empty());
    assert!(select(path, &old.replace("public_image", "other_image")).is_empty());
    let helper = r#"fn admitted_image_bytes(bytes: bytes::Bytes, permit: SemaphorePermit<'static>) -> bytes::Bytes {
    bytes::Bytes::from_owner(AdmittedImageBytes { bytes, _permit: permit })
}"#;
    assert!(select(path, helper).is_empty());
    for replacement in [
        "bytes",
        "bytes.clone()",
        "drop(permit); bytes",
        "let _permit = permit; bytes",
        "let _ = permit; bytes",
    ] {
        let regressed = helper.replace(
            "bytes::Bytes::from_owner(AdmittedImageBytes { bytes, _permit: permit })",
            replacement,
        );
        assert_eq!(select(path, &regressed).len(), 1, "{regressed}");
    }
    assert!(
        select(
            path,
            &helper.replace(
                "bytes::Bytes::from_owner(AdmittedImageBytes { bytes, _permit: permit })",
                "other_backing_owner(bytes, permit)"
            )
        )
        .is_empty()
    );
}

#[test]
fn credential_broker_exchange_deadline_owner_review_checks_wait_and_pipe_join() {
    let path = "crates/utils/rustok-build-publication/src/credentials.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-CREDENTIAL-BROKER-EXCHANGE-DEADLINE")
            .collect::<Vec<_>>()
    };
    let old = r#"impl RegistryCredentialBroker for CommandRegistryCredentialBroker {
    async fn acquire(&self) -> Result<()> {
        stdin.write_all(&request).await.map_err(error)?;
        drop(stdin);
        let output = tokio::spawn(read_bounded(stdout));
        let status = timeout(minimum_ttl, child.wait()).await.map_err(error)?.map_err(error)?;
        let output = output.await.map_err(error)?.map_err(error)?;
        Ok(())
    }
}"#;
    let hits = select(path, old);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 6);
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(hits[0].evidence, rustok_doctor::Evidence::Ast);
    assert!(select("src/credentials.rs", old).is_empty());
    for unknown in [
        old.replace("CommandRegistryCredentialBroker", "OtherBroker"),
        old.replace("child.wait()", "whole_exchange()"),
        old.replace("tokio::spawn(read_bounded(stdout))", "owned_reader(stdout)"),
        old.replace("let output = output.await", "let output = other.await"),
    ] {
        assert!(select(path, &unknown).is_empty(), "{unknown}");
    }
    let helper = r#"async fn collect_broker_response() -> Result<Vec<u8>> {
    let write = async move { stdin.write_all(request).await.map_err(error) };
    let read = async move { read_bounded(stdout).await.map_err(error) };
    let ((), output, ()) = timeout(execution_timeout, async { tokio::try_join!(write, read, wait) }).await.map_err(error)??;
    Ok(output)
}"#;
    assert!(select(path, helper).is_empty());
    let unbounded = helper.replace("timeout(execution_timeout, async { tokio::try_join!(write, read, wait) }).await.map_err(error)??", "tokio::try_join!(write, read, wait)?");
    assert_eq!(select(path, &unbounded).len(), 1);
    assert!(
        select(
            path,
            &unbounded.replace(
                "stdin.write_all(request).await",
                "bounded_write(stdin, request).await"
            )
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &unbounded.replace("write, read, wait", "write, other, wait")
        )
        .is_empty()
    );
}

#[test]
fn media_multipart_deadline_owner_review_checks_reads_and_resets() {
    let path = "crates/modules/rustok-media/src/controllers/mod.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-MEDIA-MULTIPART-READ-DEADLINE")
            .collect::<Vec<_>>()
    };
    let old = r#"pub async fn upload(mut multipart: Multipart) -> Result<()> {
    while let Some(field) = multipart.next_field().await.map_err(error)? {
        let bytes = field.bytes().await.map_err(error)?;
        save(bytes).await?;
    }
    Ok(())
}
async fn upload_profile_image(mut multipart: Multipart) -> Result<()> {
    let field = multipart.next_field().await?.ok_or(error)?;
    let bytes = field.bytes().await?;
    if multipart.next_field().await?.is_some() { return Err(error()); }
    Ok(())
}"#;
    let hits = select(path, old);
    assert_eq!(
        hits.iter().map(|f| f.line).collect::<Vec<_>>(),
        [2, 3, 9, 10, 11]
    );
    assert!(
        hits.iter()
            .all(|f| f.confidence == rustok_doctor::Confidence::Heuristic
                && f.evidence == rustok_doctor::Evidence::Ast)
    );
    assert!(select("src/controllers/mod.rs", old).is_empty());
    let fixed = old
        .replace(
            "multipart.next_field().await",
            "read_multipart_before(deadline, multipart.next_field()).await",
        )
        .replace(
            "field.bytes().await",
            "read_multipart_before(deadline, field.bytes()).await",
        );
    assert!(select(path, &fixed).is_empty());
    let reset = fixed.replace(
        "read_multipart_before(deadline",
        "read_multipart_before(Instant::now() + MULTIPART_READ_TIMEOUT",
    );
    let hits = select(path, &reset);
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|f| f.rule_name.contains("Restarts")));
    let old_helper = r#"async fn read_multipart_before<T>(deadline: Instant, read: impl Future<Output=T>) -> Result<T> {
    tokio::time::timeout(MULTIPART_READ_TIMEOUT, read).await.map_err(error)
}"#;
    assert_eq!(select(path, old_helper).len(), 1);
    assert!(
        select(
            path,
            &old_helper.replace("timeout(MULTIPART_READ_TIMEOUT", "timeout_at(deadline")
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &old.replace("fn upload(", "fn other_upload(")
                .replace("fn upload_profile_image", "fn other_profile_image")
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &old.replace("multipart.next_field()", "other.next_field()")
                .replace("field.bytes()", "other.bytes()")
        )
        .is_empty()
    );
}

#[test]
fn storage_probe_waiter_cancellation_owner_review_checks_guard_through_cleanup() {
    let path = "apps/server/src/services/storage_health_probe.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-STORAGE-PROBE-WAITER-CANCELLATION")
            .collect::<Vec<_>>()
    };
    let inline = r#"pub async fn probe_storage_backend(ctx: &Ctx, storage: &StorageRuntime) -> Result<()> {
    let state = storage_health_probe_state(ctx);
    let _operation_guard = state.operation_lock.lock().await;
    let probe = storage_health_probe_key(&state)?;
    if storage.objects.put_opts(&probe, data, options).await.is_err() {
        if storage.objects.delete(&probe).await.is_err() { report(); }
        return Err(error());
    }
    storage.objects.delete(&probe).await.map_err(error)?;
    Ok(())
}"#;
    let hits = select(path, inline);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 3);
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert_eq!(hits[0].evidence, rustok_doctor::Evidence::Ast);
    assert!(select("src/storage_health_probe.rs", inline).is_empty());
    assert!(
        select(
            path,
            &inline.replace("operation_lock.lock()", "other_lock.lock()")
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &inline.replace(
                "storage.objects.put_opts(&probe, data, options).await",
                "owned_write().await"
            )
        )
        .is_empty()
    );
    let current = r#"async fn run_owned_storage_probe() -> Result<()> {
    let guard = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT,
        await_worker_startup_or_stop(stop, Arc::clone(&state.operation_lock).lock_owned()))
        .await.map_err(error)?.ok_or_else(error)?;
    tokio::spawn(async move {
        let _guard = guard;
        let result = operation.await;
        record_backend_health(result.is_ok());
        result
    }).await.map_err(error)?
}"#;
    assert!(select(path, current).is_empty());
    for regression in [
        current.replace("let _guard = guard;", ""),
        current.replace("let _guard = guard;", "drop(guard);"),
        current.replace("let _guard = guard;", "let _ = guard;"),
        current.replace(
            "let _guard = guard;",
            "let guard_alias = guard; drop(guard_alias);",
        ),
    ] {
        let hits = select(path, &regression);
        assert_eq!(hits.len(), 1, "{regression}");
        assert!(hits[0].rule_name.contains("Does Not Retain"));
    }
    let direct = current.replace("tokio::spawn(async move {\n        let _guard = guard;\n        let result = operation.await;\n        record_backend_health(result.is_ok());\n        result\n    }).await.map_err(error)?", "operation.await");
    assert_eq!(select(path, &direct).len(), 1);
    assert!(
        select(
            path,
            &current.replace("let _guard = guard;", "let owned = transfer(guard);")
        )
        .is_empty()
    );
}

#[test]
fn storage_probe_owned_task_is_not_an_unnecessary_spawn() {
    let path = "apps/server/src/services/storage_health_probe.rs";
    let current = r#"async fn run_owned_storage_probe(
    state: &StorageHealthProbeState,
    stop: &StopHandle,
    operation: impl Future<Output = Result<()>> + Send + 'static,
    record_backend_health: impl FnOnce(bool) + Send + 'static,
) -> Result<()> {
    let guard = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT,
        await_worker_startup_or_stop(stop, Arc::clone(&state.operation_lock).lock_owned()))
        .await.map_err(error)?.ok_or_else(error)?;
    tokio::spawn(async move {
        let _guard = guard;
        let result = operation.await;
        record_backend_health(result.is_ok());
        result
    }).await.map_err(error)?
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| {
                f.pattern_id == "P-RUST-UNNECESSARY-TASK-SPAWN"
                    || f.pattern_id == "P-STORAGE-PROBE-WAITER-CANCELLATION"
            })
            .collect::<Vec<_>>()
    };
    assert!(selected(path, current).is_empty());
    let outside = selected("src/storage_health_probe.rs", current);
    assert_eq!(outside.len(), 1);
    assert_eq!(outside[0].pattern_id, "P-RUST-UNNECESSARY-TASK-SPAWN");
    for insecure in [
        current.replace("let _guard = guard;", ""),
        current.replace("let _guard = guard;", "let _ = guard;"),
        current.replace("let _guard = guard;", "drop(guard);"),
        current.replace(
            "let _guard = guard;",
            "let retained = guard; drop(retained);",
        ),
    ] {
        let hits = selected(path, &insecure);
        assert_eq!(hits.len(), 2, "{insecure}");
        assert!(
            hits.iter()
                .any(|f| f.pattern_id == "P-STORAGE-PROBE-WAITER-CANCELLATION")
        );
        assert!(
            hits.iter()
                .any(|f| f.pattern_id == "P-RUST-UNNECESSARY-TASK-SPAWN")
        );
    }
    for unknown in [
        current.replace("let _guard = guard;", "let _guard = opaque(guard);"),
        current.replace("operation_lock", "other_lock"),
        current.replace(".await.map_err(error)?.ok_or_else(error)?;", ".await;"),
        current.replace(".ok_or_else(error)?;", ".ok_or_else(error);"),
        current.replace(
            "record_backend_health(result.is_ok());",
            "opaque_record(result.is_ok());",
        ),
        current.replace("run_owned_storage_probe", "other_worker"),
        current.replace("async move", "async"),
    ] {
        let hits = selected(path, &unknown);
        assert_eq!(hits.len(), 1, "{unknown}");
        assert_eq!(hits[0].pattern_id, "P-RUST-UNNECESSARY-TASK-SPAWN");
    }
    let same_line = format!(
        "{} async fn other() {{ tokio::spawn(async {{ work().await }}).await; }}",
        current.replace('\n', " ")
    );
    let hits = selected(path, &same_line);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].pattern_id, "P-RUST-UNNECESSARY-TASK-SPAWN");
    assert_eq!(hits[0].line, 1);
}

#[test]
fn storage_probe_cleanup_verification_owner_review_checks_absence_confirmation() {
    let path = "apps/server/src/services/storage_health_probe.rs";
    let select = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-STORAGE-PROBE-CLEANUP-VERIFICATION")
            .collect::<Vec<_>>()
    };
    let old = r#"async fn probe_storage_io() -> Result<()> {
    let cleanup = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT, storage.objects.delete(probe)).await;
    if !matches!(cleanup, Ok(Ok(()))) { return Err(error()); }
    round_trip.map_err(str::to_owned)
}"#;
    let hits = select(path, old);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 2);
    assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
    assert!(select("src/storage_health_probe.rs", old).is_empty());
    assert!(select(path, &old.replace("probe_storage_io", "other_probe")).is_empty());
    let fixed = r#"async fn probe_storage_io() -> Result<()> {
    let cleanup = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT, async {
        match storage.objects.delete(probe).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        match storage.objects.head(probe).await {
            Err(object_store::Error::NotFound { .. }) => Ok(true),
            Ok(_) => Ok(false),
            Err(error) => Err(error),
        }
    }).await;
    if !matches!(cleanup, Ok(Ok(true))) { return Err(error()); }
    round_trip.map_err(str::to_owned)
}"#;
    assert!(select(path, fixed).is_empty());
    let false_positive = fixed.replace("Ok(_) => Ok(false)", "Ok(_) => Ok(true)");
    assert_eq!(select(path, &false_positive).len(), 1);
    assert!(
        select(
            path,
            &false_positive.replace(
                "matches!(cleanup, Ok(Ok(true)))",
                "matches!(cleanup, Ok(Ok(false)))"
            )
        )
        .is_empty()
    );
    assert!(
        select(
            path,
            &old.replace("storage.objects.delete(probe)", "verified_delete(probe)")
        )
        .is_empty()
    );
}

#[test]
fn rate_limiter_absence_bypass_is_generic_to_graphql_enforcement_extensions() {
    let rule = "P-RUST-RATE-LIMITER-ABSENCE-BYPASS";
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == rule)
            .collect::<Vec<_>>()
    };
    let bypass = r#"use async_graphql::extensions::{Extension, NextExecute};
impl Extension for SomeModulePolicy {
    async fn execute(&self, ctx: &ExtensionContext<'_>, operation_name: Option<&str>, next: NextExecute<'_>) -> Response {
        let Some(limiter) = self.limiter.as_ref() else {
            return next.run(ctx, operation_name).await;
        };
        let Some(policy) = ctx.data_opt::<DocumentPolicy>() else {
            return next.run(ctx, operation_name).await;
        };
        for key in policy.keys() {
            match limiter.0.check_rate_limit(&key).await { Ok(()) => {}, Err(_) => return denied() }
        }
        next.run(ctx, operation_name).await
    }
}"#;
    for path in [
        "crates/module_a/src/graphql.rs",
        "crates/module_b/src/graphql/policy.rs",
        "apps/server/src/api.rs",
    ] {
        let hits = selected(path, bypass);
        assert_eq!(hits.len(), 1, "{path}");
        assert_eq!(hits[0].line, 4);
        assert_eq!(hits[0].confidence, rustok_doctor::Confidence::Heuristic);
        assert_eq!(hits[0].evidence, rustok_doctor::Evidence::Ast);
    }
    assert_eq!(
        selected(
            "src/policy.rs",
            &bypass.replace("self.limiter.as_ref()", "self.rate_limiter.as_deref()")
        )
        .len(),
        1
    );
    let qualified = bypass
        .replace(
            "use async_graphql::extensions::{Extension, NextExecute};",
            "",
        )
        .replace(
            "impl Extension for",
            "impl async_graphql::extensions::Extension for",
        )
        .replace(
            "next: NextExecute",
            "next: async_graphql::extensions::NextExecute",
        );
    assert_eq!(selected("src/policy.rs", &qualified).len(), 1);
    let blocked = bypass.replacen(
        "return next.run(ctx, operation_name).await;",
        "return unavailable();",
        1,
    );
    assert!(selected("src/policy.rs", &blocked).is_empty());
    for unknown in [
        bypass.replace("async_graphql::extensions", "custom::extensions"),
        bypass.replace("check_rate_limit", "observe"),
        bypass.replace("self.limiter.as_ref()", "self.policy.as_ref()"),
        bypass.replace(
            "        for key",
            "        let limiter = replacement;\n        for key",
        ),
        bypass.replace("let Some(limiter)", "#[cfg(test)] let Some(limiter)"),
    ] {
        assert!(selected("src/policy.rs", &unknown).is_empty(), "{unknown}");
    }
}

#[test]
fn validation_success_fallback_covers_equivalent_direct_boolean_adapters() {
    let source = r#"async fn should_admit(input: Input) -> bool {
    let positive_a = validate(input).unwrap_or(true);
    let positive_b = authorize(input).await.unwrap_or_else(|_| true);
    let positive_c = can_access(input).unwrap_or_else(|| { true });
    let positive_d = has_permission(input).map_or(true, |decision| decision);
    let safe = validate(input).unwrap_or_else(|_| false);
    let safe_map = authorize(input).map_or(false, |decision| decision);
    let unrelated = parse(input).unwrap_or_else(|_| true);
    let transformed = validate(input).map_or(true, |decision| !decision);
    let effect = validate(input).unwrap_or_else(|_| { log(); true });
    let unknown = config.unwrap_or_else(|| true);
    positive_a
}"#;
    let hits = rustok_doctor::scan_source(Path::new("src/service.rs"), source)
        .into_iter()
        .filter(|f| f.pattern_id == "P-RUST-VALIDATION-FAIL-OPEN")
        .collect::<Vec<_>>();
    assert_eq!(
        hits.iter().map(|f| f.line).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
}

#[test]
fn credential_error_as_denial_distinguishes_unavailable_verification() {
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-CREDENTIAL-ERROR-AS-DENIAL")
            .collect::<Vec<_>>()
    };
    let source = r#"use rustok_auth::verify_password_async;
use crate::auth::verify_password;
use crate::services::oauth_app::OAuthAppService;
async fn authenticate() -> Result<(), Error> {
    let first = verify_password_async(candidate, hash).await.map_err(|_| Error::InvalidCredentials)?;
    let second = OAuthAppService::verify_client_secret_async(candidate, hash).await.map_err(|_| ProtocolError::invalid_client("denied"))?;
    let third = rustok_auth::verify_password(candidate, hash).unwrap_or(false);
    let fourth = crate::auth::verify_password_async(candidate, hash).await.unwrap_or_else(|_| { false });
    let fifth = OAuthAppService::verify_client_secret(candidate, hash).unwrap_or_default();
    let sixth = verify_password(candidate, hash).map_err(|_| Error::Unauthorized("denied".into()))?;
    let seventh = verify_password(candidate, hash).map_or(false, |decision| decision);
    let eighth = verify_password(candidate, hash).map_err(|_error| Error::InvalidCredentials)?;
    let valid = verify_password_async(candidate, hash).await.map_err(Error::from)?;
    let transformed_decision = verify_password(candidate, hash).map_or(false, |decision| !decision);
    let classified = OAuthAppService::verify_client_secret_async(candidate, hash).await.map_err(|error| classify(error))?;
    let unavailable = verify_password(candidate, hash).map_err(|_| Error::Unavailable)?;
    let parse = Uuid::parse_str(input).map_err(|_| ProtocolError::invalid_client("malformed"))?;
    let unrelated = other::verify_password(candidate, hash).unwrap_or(false);
    let unrelated_method = verifier.verify_password(candidate, hash).unwrap_or(false);
    let observed = verify_password(candidate, hash).unwrap_or_else(|_| { record_unavailable(); false });
    let transformed = verify_password(candidate, hash).map_err(|_| custom_denial())?;
    let unawaited = verify_password_async(candidate, hash).unwrap_or(false);
    let wrong_await = verify_password(candidate, hash).await.unwrap_or(false);
    Ok(())
}
#[cfg(test)]
fn test_only() { verify_password(candidate, hash).unwrap_or(false); }
fn shadowed(verify_password: fn(Candidate, Hash) -> Option<bool>) {
    verify_password(candidate, hash).unwrap_or(false);
}
fn local_import() {
    use other::verify_password;
    verify_password(candidate, hash).unwrap_or_default();
}
mod nested {
    fn unrelated() { verify_password(candidate, hash).unwrap_or(false); }
}
"#;
    for path in ["apps/server/src/oauth.rs", "crates/module/src/auth.rs"] {
        let hits = selected(path, source);
        assert_eq!(
            hits.iter().map(|finding| finding.line).collect::<Vec<_>>(),
            [5, 6, 7, 8, 9, 10, 11, 12],
            "{hits:?}"
        );
        assert!(hits.iter().all(|finding| finding.confidence
            == rustok_doctor::Confidence::Heuristic
            && finding.evidence == rustok_doctor::Evidence::Ast));
    }
    let unknown = source.replace(
        "use crate::services::oauth_app::OAuthAppService;",
        "use custom::OAuthAppService;",
    );
    assert_eq!(selected("src/auth.rs", &unknown).len(), 6);
    assert!(
        selected(
            "src/auth.rs",
            "fn unrelated() { verify_password(candidate, hash).unwrap_or(false); }"
        )
        .is_empty()
    );
    assert!(selected("tests/auth.rs", source).is_empty());
}

#[test]
fn graphql_internal_error_disclosure_tracks_bound_backend_error_only() {
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .collect::<Vec<_>>()
    };
    let source = r#"use async_graphql::{Error, FieldError};
use rustok_api::{TenantContext, graphql::{GraphQLError, require_module_enabled}};
use sea_orm::{EntityTrait, QueryFilter};
fn map_error(error: OwnerError) -> FieldError {
    match error {
        OwnerError::Database(inner) => { <FieldError as GraphQLError>::internal_error(&inner.to_string()) }
        OwnerError::Configuration(message) => FieldError::internal_error(&message),
        OwnerError::Storage(inner) => async_graphql::Error::new(inner.to_string()),
        OwnerError::Validation(message) => FieldError::new(message),
        OwnerError::NotFound(inner) => FieldError::new(inner.to_string()),
        OwnerError::Transport(inner) => FieldError::internal_error("Operation failed"),
    }
}
async fn lookup() -> Result<(), FieldError> {
    let result = service.get(id).await.map_err(|error| <FieldError as GraphQLError>::internal_error(&error.to_string()))?;
    let rows = records::Entity::find().filter(condition).all(&db).await.map_err(|error| Error::new(error.to_string()))?;
    let owner = service.get(id).await.map_err(|error| Error::new(error.to_string()))?;
    let unknown = repository.all(&db).await.map_err(|error| Error::new(error.to_string()))?;
    let bounded = service.get(id).await.map_err(|error| <FieldError as GraphQLError>::internal_error("unavailable"))?;
    let other = service.get(id).await.map_err(|error| <FieldError as GraphQLError>::internal_error(&safe_message.to_string()))?;
    match load() {
        Ok(value) => value,
        Err(error) => return Err(<async_graphql::FieldError as rustok_api::graphql::GraphQLError>::internal_error(&error.to_string())),
    };
    Ok(())
}
fn shadowed(error: BackendError) -> FieldError {
    use custom::FieldError;
    match error { BackendError::Database(inner) => FieldError::new(inner.to_string()) }
}
impl<Error> Custom<Error> {
    fn shadow(error: OwnerError) -> Error { match error { OwnerError::Database(inner) => Error::new(inner.to_string()) } }
}
#[cfg(test)]
fn fixture(error: Error) { match error { OwnerError::Database(inner) => FieldError::new(inner.to_string()) }; }
"#;
    for path in [
        "apps/server/src/graphql.rs",
        "crates/module/src/transport.rs",
    ] {
        let hits = selected(path, source);
        let mut lines = hits.iter().map(|finding| finding.line).collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, [6, 7, 8, 15, 16, 23], "{hits:?}");
        assert!(hits.iter().all(|finding| finding.confidence
            == rustok_doctor::Confidence::Heuristic
            && finding.evidence == rustok_doctor::Evidence::Ast));
    }
    let unrelated = source
        .replace(
            "use async_graphql::{Error, FieldError};",
            "use custom::{Error, FieldError};",
        )
        .replace(
            "use rustok_api::{TenantContext, graphql::{GraphQLError, require_module_enabled}};",
            "use custom::GraphQLError;",
        );
    let hits = selected("src/graphql.rs", &unrelated);
    // Only the fully qualified real constructors survive the unrelated imports.
    assert_eq!(hits.len(), 2, "{hits:?}");
}

#[test]
fn http_internal_error_disclosure_requires_canonical_500_and_raw_binding() {
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .collect::<Vec<_>>()
    };
    let source = r#"use rustok_web::HttpError;
use axum::http::StatusCode;
use crate::error::http_error;
fn internal_error(description: impl Into<String>) -> Error {
    http_error(HttpError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", description))
}
fn typed(error: OwnerError) -> HttpError {
    match error {
        OwnerError::Database(inner) => HttpError::internal(inner.to_string()),
        OwnerError::Validation(message) => HttpError::bad_request("invalid", message),
        OwnerError::Storage(inner) => HttpError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", inner.to_string()),
        OwnerError::Internal(inner) => { tracing::warn!(%inner); HttpError::internal(inner.to_string()) }
        _ => HttpError::internal("bounded"),
    }
}
async fn read() -> Result<Record, Error> {
    let one = repo.load(id).await.map_err(|error| internal_error(format!("load failed: {error}")))?;
    let two = repo.load(id).await.map_err(|error| HttpError::internal(format!("load failed: {:?}", error)))?;
    let three = repo.load(id).await.map_err(|error| HttpError::internal(format!("escaped {{error}}")))?;
    let four = repo.load(id).await.map_err(|error| HttpError::internal(format!("{error}", error = "bounded")))?;
    let five = repo.load(id).await.map_err(|error| HttpError::new(StatusCode::CONFLICT, "conflict", error.to_string()))?;
    let six = repo.load(id).await.map_err(|error| OtherError::internal_error(error.to_string()))?;
    let seven = repo.load(id).await.map_err(|error| HttpError::internal(sanitize(error)))?;
    Ok(one)
}
fn alias(error: OwnerError) -> HttpError {
    let message = error.to_string();
    match error {
        OwnerError::Database(_) | OwnerError::Storage(_) => HttpError::internal(message),
        OwnerError::Internal(_) => HttpError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message),
        OwnerError::Validation(message) => HttpError::internal(message),
        OwnerError::Conflict(_) => HttpError::conflict("conflict", message),
    }
}
fn no_alias(error: OwnerError) -> HttpError {
    let message = public_message(&error);
    match error { OwnerError::Database(_) => HttpError::internal(message) }
}
fn replaced_alias(error: OwnerError) -> HttpError {
    let mut message = error.to_string();
    message = public_message(&error);
    match error { OwnerError::Database(_) => HttpError::internal(message) }
}
fn observed_alias(error: OwnerError) -> HttpError {
    let message = error.to_string();
    observe();
    match error { OwnerError::Database(_) => HttpError::internal(message) }
}
fn controlled(error: AdminError) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, format!("ServerError|{error}"))
}
#[cfg(test)]
fn test_only() { let _ = get().map_err(|error| HttpError::internal(error.to_string())); }
"#;
    for path in ["apps/server/src/controllers.rs", "crates/other/src/http.rs"] {
        let hits = selected(path, source);
        let mut lines = hits.iter().map(|finding| finding.line).collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, [9, 11, 12, 17, 18, 29, 30], "{hits:?}");
        assert!(
            hits.iter()
                .all(|finding| finding.confidence == rustok_doctor::Confidence::Heuristic)
        );
    }
    let unrelated = source.replace("use rustok_web::HttpError;", "use custom::HttpError;");
    assert!(selected("src/http.rs", &unrelated).is_empty());
}

#[test]
fn local_http_internal_error_disclosure_requires_visible_response_message_projection() {
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("crates/module/src/http.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .collect::<Vec<_>>()
    };
    let source = r#"use axum::{Json, http::StatusCode, response::{IntoResponse, Response}};
use serde::Serialize;
struct LocalHttpError { status: StatusCode, code: Code, message: String }
#[derive(Serialize)]
struct Envelope<'a> { errors: Vec<PublicError<'a>> }
#[derive(Serialize)]
struct PublicError<'a> { message: &'a str, code: &'a str }
impl LocalHttpError {
    fn new(status: StatusCode, code: Code, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }
    fn internal_error(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, Code::Internal, message)
    }
    fn envelope(&self) -> Envelope<'_> {
        Envelope { errors: vec![PublicError { message: self.message.as_str(), code: self.code.as_str() }] }
    }
}
impl IntoResponse for LocalHttpError {
    fn into_response(self) -> Response { (self.status, Json(self.envelope())).into_response() }
}
fn map_error(error: OwnerError) -> LocalHttpError {
    match error {
        OwnerError::Database(inner) => LocalHttpError::internal_error(inner.to_string()), // DETECT
        OwnerError::Configuration(message) => { tracing::warn!(%message); LocalHttpError::internal_error(message) }, // DETECT
        OwnerError::Validation(message) => LocalHttpError::new(StatusCode::BAD_REQUEST, Code::Invalid, message),
        _ => LocalHttpError::internal_error("fixed message"),
    }
}
async fn lookup() -> Result<(), LocalHttpError> {
    let _ = lookup_record().await.map_err(|error| LocalHttpError::new(StatusCode::INTERNAL_SERVER_ERROR, Code::Internal, error.to_string()))?; // DETECT_DIRECT
    let _ = lookup_record().await.map_err(|error| LocalHttpError::internal_error(format!("failed: {error}")))?; // DETECT
    let _ = lookup_record().await.map_err(|error| LocalHttpError::internal_error(sanitize(error)))?;
    Ok(())
}
fn alias(error: OwnerError) -> LocalHttpError {
    let message = error.to_string();
    match error { OwnerError::Database(_) => LocalHttpError::internal_error(message), _ => LocalHttpError::internal_error("fixed") } // DETECT
}
fn generic<LocalHttpError>(error: OwnerError) -> LocalHttpError {
    match error { OwnerError::Database(inner) => LocalHttpError::internal_error(inner.to_string()) }
}
"#;
    let expected = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| line.contains("// DETECT").then_some(index + 1))
        .collect::<Vec<_>>();
    let hits = selected(source);
    let lines = hits.iter().map(|finding| finding.line).collect::<Vec<_>>();
    assert_eq!(lines, expected, "{hits:?}");
    assert!(
        hits.iter()
            .all(|finding| finding.message.contains("file-local HTTP 500"))
    );
    for variant in [
        source.replace(
            "message: self.message.as_str()",
            "message: sanitize(&self.message)",
        ),
        source.replace(
            "struct PublicError<'a> { message:",
            "struct PublicError<'a> { #[serde(skip_serializing)] message:",
        ),
        source.replace(
            "impl IntoResponse for LocalHttpError",
            "impl custom::IntoResponse for LocalHttpError",
        ),
        source.replace("message: message.into()", "message: sanitize(message)"),
        source.replace("Json(self.envelope())", r#"Json("fixed")"#),
        source.replace(
            "Self { status, code, message: message.into() }",
            "Self { status: StatusCode::BAD_REQUEST, code, message: message.into() }",
        ),
    ] {
        assert!(selected(&variant).is_empty(), "{variant}");
    }
    let direct = source.replace("Json(self.envelope())", "self.message");
    assert_eq!(selected(&direct).len(), expected.len());
    let non500 = source.replace(
        "Self::new(StatusCode::INTERNAL_SERVER_ERROR, Code::Internal, message)",
        "Self::new(StatusCode::BAD_REQUEST, Code::Invalid, message)",
    );
    let hits = selected(&non500);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(
        non500
            .lines()
            .nth(hits[0].line - 1)
            .unwrap()
            .contains("// DETECT_DIRECT")
    );
}

#[test]
fn server_fn_internal_error_disclosure_requires_visible_endpoint_return() {
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("crates/module/admin/src/transport.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .collect::<Vec<_>>()
    };
    let source = r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
fn map_owner(err: rustok_demo::OwnerError) -> ServerFnError {
    match err {
        rustok_demo::OwnerError::Configuration(msg) => ServerFnError::new(format!("Configuration error: {msg}")),
        rustok_demo::OwnerError::Database(inner) => { tracing::warn!(%inner); ServerFnError::ServerError(inner.to_string()) },
        rustok_demo::OwnerError::Validation(msg) => ServerFnError::new(msg),
        rustok_demo::OwnerError::Storage(inner) => ServerFnError::new("bounded"),
        rustok_demo::OwnerError::Internal(inner) => ServerFnError::new(format!("{{inner}}")),
        rustok_demo::OwnerError::Backend(inner) => ServerFnError::new(format!("{inner}", inner = "bounded")),
        rustok_demo::OwnerError::Serialization(inner) if safe(&inner) => ServerFnError::new(inner.to_string()),
        _ => ServerFnError::new("unavailable"),
    }
}
#[server(prefix = "/api/fn", endpoint = "demo/read")]
async fn read() -> Result<Record, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        service().read().await.map_err(map_owner)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new("SSR required"))
    }
}
#[server]
async fn repeated() -> Result<Record, ServerFnError> {
    service().read().await.map_err(map_owner)
}
"#;
    let hits = selected(source);
    assert_eq!(
        hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        [5, 6],
        "{hits:?}"
    );
    assert!(
        hits.iter()
            .all(|hit| hit.confidence == rustok_doctor::Confidence::Heuristic)
    );

    // No recognized caller, custom encoding, non-SSR, and discarded or
    // transformed results must not be treated as a returned endpoint error.
    for variant in [
        source
            .replace(
                "#[server(prefix = \"/api/fn\", endpoint = \"demo/read\")]",
                "#[cfg(feature = \"ssr\")]",
            )
            .replace("#[server]", ""),
        source
            .replace(
                "endpoint = \"demo/read\"",
                "endpoint = \"demo/read\", output = CustomCodec",
            )
            .replace("#[server]", "#[server(output = CustomCodec)]"),
        source.replace(
            "service().read().await.map_err(map_owner)",
            "service().read().await.map_err(map_owner); Ok(record)",
        ),
        source.replace(
            "service().read().await.map_err(map_owner)",
            "service().read().await.map_err(map_owner).or_else(redact)",
        ),
        source.replace(
            "service().read().await.map_err(map_owner)",
            "{ let map_owner = redact; service().read().await.map_err(map_owner) }",
        ),
        source.replace("use leptos::prelude::*;", "use unrelated::prelude::*;"),
        source.replace(
            "use leptos::prelude::*;",
            "use leptos::prelude::*; use unrelated::*;",
        ),
        source.replace(
            "use leptos::prelude::*;",
            "use leptos::prelude::*; use unrelated::ServerFnError;",
        ),
        source.replace(
            "use leptos::prelude::*;",
            "use leptos::prelude::*; use unrelated::format;",
        ),
        source.replace(
            "use leptos::prelude::*;",
            "use leptos::prelude::*; use unrelated as rustok_demo;",
        ),
        source.replace("rustok_demo::OwnerError)", "unrelated::OwnerError)"),
        source.replace("fn map_owner(err", "fn map_unused(err"),
        source.replace("fn map_owner(err", "fn map_owner<ServerFnError>(err"),
        source.replace("fn map_owner(err", "#[cfg(test)]\nfn map_owner(err"),
    ] {
        assert!(selected(&variant).is_empty(), "{variant}");
    }
}

#[test]
fn graphql_internal_error_disclosure_requires_explicit_database_code_and_raw_message() {
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("crates/module/src/graphql.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .collect::<Vec<_>>()
    };
    let source = r#"use async_graphql::{ErrorExtensions, Error, FieldError};
fn map_error(error: NavigationError) -> async_graphql::Error {
    let code = match &error {
        NavigationError::Database(_) => "INTERNAL_SERVER_ERROR",
        NavigationError::Validation(_) => "BAD_REQUEST",
        _ => "OPERATION_FAILED",
    };
    async_graphql::Error::new(error.to_string()).extend_with(|_, ext| ext.set("code", code))
}
fn map_other(error: crate::OwnerError) -> FieldError {
    let code = match &error {
        crate::OwnerError::Database(_) => "INTERNAL_ERROR",
        _ => "UNAVAILABLE",
    };
    FieldError::new(error.to_string()).extend_with(|_, ext| { ext.set("code", code); })
}
"#;
    let hits = selected(source);
    assert_eq!(
        hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        [8, 15],
        "{hits:?}"
    );
    assert!(
        hits.iter()
            .all(|hit| hit.confidence == rustok_doctor::Confidence::Heuristic)
    );

    let first = source.split("fn map_other").next().unwrap();
    for variant in [
        first.replace("INTERNAL_SERVER_ERROR", "BAD_USER_INPUT"),
        first.replace(
            "NavigationError::Database(_)",
            "NavigationError::Storage(_)",
        ),
        first.replace(
            "NavigationError::Database(_)",
            "NavigationError::Database(_) if allow()",
        ),
        first.replace(
            "NavigationError::Database(_)",
            "NavigationError::Database(source)",
        ),
        first.replace("match &error", "match &another"),
        first.replace("let code", "let mut code"),
        first
            .replace("let code", "let error")
            .replace("ext.set(\"code\", code)", "ext.set(\"code\", error)"),
        first.replace("error.to_string()", "\"Database unavailable\""),
        first.replace("error.to_string()", "public_message(error)"),
        first.replace("error.to_string()", "another.to_string()"),
        first.replace("ext.set(\"code\", code)", "ext.set(\"code\", \"PUBLIC\")"),
        first.replace("ext.set(\"code\", code)", "ext.set(\"message\", code)"),
        first
            .replace("|_, ext|", "|_, code|")
            .replace("ext.set(\"code\", code)", "code.set(\"code\", code)"),
        first.replace(
            "ext.set(\"code\", code)",
            "{ ext.set(\"code\", code); ext.set(\"additional\", \"value\"); }",
        ),
        first.replace(
            "    async_graphql::Error::new",
            "    observe();\n    async_graphql::Error::new",
        ),
        first.replace(
            "    async_graphql::Error::new",
            "    use custom::ErrorExtensions;\n    async_graphql::Error::new",
        ),
        first.replace(
            "use async_graphql::{ErrorExtensions, Error, FieldError};",
            "use async_graphql::{Error, FieldError}; use custom::ErrorExtensions;",
        ),
        first.replace(
            "use async_graphql::{ErrorExtensions, Error, FieldError};",
            "use custom as async_graphql; use async_graphql::ErrorExtensions;",
        ),
        first.replace("-> async_graphql::Error", "-> custom::Error"),
        first.replace("NavigationError::Database(_)", "OtherError::Database(_)"),
        first.replace("fn map_error", "#[cfg(test)]\nfn map_error"),
    ] {
        assert!(selected(&variant).is_empty(), "{variant}");
    }
}

#[test]
fn managed_child_ambient_environment_requires_configured_spawn_without_clear() {
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("crates/module/src/process.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-MANAGED-CHILD-AMBIENT-ENVIRONMENT")
            .collect::<Vec<_>>()
    };
    let source = r#"#[cfg(all(feature = "broker", not(target_os = "windows")))]
use tokio::{process::Command, time::sleep};
impl ManagedBroker {
    #[cfg(all(feature = "broker", not(target_os = "windows")))]
    fn start(config: &ConnectorConfig) -> Result<Child, Error> {
        let mut command = Command::new(&config.bundled.executable);
        command.args(&config.bundled.arguments)
            .envs(&config.bundled.environment)
            .env_remove("BROKER_OLD_PATH")
            .env("BROKER_ROOT_PASSWORD", &config.external.password)
            .env("BROKER_TCP_ADDRESS", format!("127.0.0.1:{}", config.bundled.port));
        if config.bundled.http_port == 0 {
            command.env("BROKER_HTTP_ENABLED", "false");
        } else {
            command.env("BROKER_HTTP_ENABLED", "true").env("BROKER_HTTP_ADDRESS", format!("127.0.0.1:{}", config.bundled.http_port));
        }
        command.spawn().map_err(map_error)
    }
}
"#;
    let hits = selected(source);
    assert_eq!(
        hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        [17],
        "{hits:?}"
    );
    assert!(
        hits.iter()
            .all(|hit| hit.confidence == rustok_doctor::Confidence::Heuristic)
    );
    let qualified = source.replace("Command::new", "std::process::Command::new");
    assert_eq!(selected(&qualified).len(), 1);

    for variant in [
        source.replace("command.args", "command.env_clear().args"),
        source.replace("command.spawn()", "command.env_clear().spawn()"),
        source.replace("command.env(\"BROKER_HTTP_ENABLED\", \"false\")", "command.env_clear().env(\"BROKER_HTTP_ENABLED\", \"false\")"),
        source.replace(".envs(&config.bundled.environment)", ".envs(&other.environment)"),
        source.replace(".envs(&config.bundled.environment)", ".envs(make_map())"),
        source.replace(".envs(&config.bundled.environment)", ".envs(&config.external.environment)"),
        source.replace("&config.external.password", "&other.password"),
        source.replace("&config.external.password", "\"public\""),
        source.replace("BROKER_ROOT_PASSWORD", "BROKER_PUBLIC_NAME"),
        source.replace("Command::new(&config.bundled.executable)", "managed_command(config)"),
        source.replace("use tokio::{process::Command, time::sleep};", "use unrelated::Command;"),
        source.replacen("feature = \"broker\"", "feature = \"other\"", 1),
        source.replace("        command.spawn()", "        configure(&mut command);\n        command.spawn()"),
        source.replace("        command.spawn()", "        let alias = &mut command;\n        alias.env_clear();\n        command.spawn()"),
        source.replace("        command.spawn()", "        let mut command = unrelated();\n        command.spawn()"),
        source.replace("        command.spawn()", "        other.spawn()"),
        source.replace("        command.spawn()", "        command.output()"),
        source.replace("command.args(&config.bundled.arguments)", "command.args(opaque!())"),
        source.replace("command.args(&config.bundled.arguments)", "command.args(configure(&mut command))"),
        source.replace("fn start(config", "#[cfg(test)]\n    fn start(config"),
        source.replace("impl ManagedBroker", "mod tokio {}\nimpl ManagedBroker"),
    ] {
        assert!(selected(&variant).is_empty(), "{variant}");
    }

    let straight = r#"fn launch(settings: &DeploymentSettings) -> Result<Child, Error> {
        let mut child = std::process::Command::new(&settings.executable);
        child.envs(&settings.environment);
        child.env("SERVICE_API_KEY", &settings.api_key);
        let process = child.spawn()?;
        Ok(process)
    }"#;
    assert_eq!(selected(straight).len(), 1);
    assert!(selected(&straight.replace("child.envs", "child.env_clear().envs")).is_empty());
}

#[test]
fn credential_form_redirect_requires_visible_secret_form_and_client_policy() {
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("crates/module/src/provider.rs"), source)
            .into_iter()
            .filter(|finding| finding.pattern_id == "P-RUST-CREDENTIAL-FORM-REDIRECT")
            .collect::<Vec<_>>()
    };
    let source = r#"#[cfg(feature = "http")]
mod adapters {
    use super::*;
    struct Verifier { client: reqwest::Client, secret_key: String }
    impl Verifier {
        fn new(secret_key: String) -> Self {
            Self {
                client: reqwest::Client::builder().timeout(duration).build().unwrap_or_default(),
                secret_key,
            }
        }
    }
    impl Verification for Verifier {
        async fn verify(&self, token: &str, remote_ip: Option<&IpAddr>) -> Result<(), Error> {
            let mut params = vec![("secret", self.secret_key.as_str()), ("response", token)];
            let ip_str;
            if let Some(ip) = remote_ip {
                ip_str = ip.to_string();
                params.push(("remoteip", &ip_str));
            }
            let response = self.client.post("https://provider.invalid/verify").form(&params).send().await.map_err(map_failure)?;
            consume(response).await
        }
    }
}
"#;
    let hits = selected(source);
    assert_eq!(
        hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        [8],
        "{hits:?}"
    );
    assert!(
        hits.iter()
            .all(|hit| hit.confidence == rustok_doctor::Confidence::Heuristic)
    );
    let safe_policy = source.replace(
        ".timeout(duration)",
        ".timeout(duration).redirect(reqwest::redirect::Policy::none())",
    );
    assert_eq!(
        selected(&safe_policy).len(),
        1,
        "default fallback re-admits redirects"
    );
    assert!(selected(&safe_policy.replace("unwrap_or_default()", "expect(\"client\")")).is_empty());
    assert_eq!(
        selected(&source.replace(".unwrap_or_default()", ".expect(\"client\")")).len(),
        1
    );
    assert_eq!(
        selected(&source.replace(
            "reqwest::Client::builder().timeout(duration).build().unwrap_or_default()",
            "reqwest::Client::new()"
        ))
        .len(),
        1
    );
    let last_none = safe_policy.replace(".redirect(reqwest::redirect::Policy::none())", ".redirect(reqwest::redirect::Policy::limited(2)).redirect(reqwest::redirect::Policy::none())").replace("unwrap_or_default()", "expect(\"client\")");
    assert!(selected(&last_none).is_empty());

    for variant in [
        source.replace("reqwest::Client::builder()", "custom::Client::builder()"),
        source.replace("reqwest::Client::builder()", "provided_builder()"),
        source.replace(".timeout(duration)", ".redirect(custom_policy())"),
        source.replace("secret_key: String }", "secret_key: CustomSecret }"),
        source.replace(
            "\"secret\", self.secret_key.as_str()",
            "\"public\", self.secret_key.as_str()",
        ),
        source.replace("self.secret_key.as_str()", "sanitized_key()"),
        source.replace(".form(&params)", ".form(&unrelated)"),
        source.replace(".post(\"https://provider.invalid/verify\")", ".post(url)"),
        source.replace(
            ".post(\"https://provider.invalid/verify\")",
            ".get(\"https://provider.invalid/verify\")",
        ),
        source.replace(".send().await", ".build()"),
        source.replace(
            "            let response",
            "            params.clear();\n            let response",
        ),
        source.replace(
            "            let response",
            "            redact(&mut params);\n            let response",
        ),
        source.replace("params.push", "other.push"),
        source.replace("remoteip", "secret"),
        source.replace("mod adapters {", "mod adapters { mod reqwest {}"),
        source.replace("use super::*;", "use unrelated as reqwest;"),
        source.replace("feature = \"http\"", "test"),
        source.replace("fn new(secret_key", "fn with_client(secret_key"),
        source.replace("async fn verify(&self", "async fn verify(&mut self"),
    ] {
        assert!(selected(&variant).is_empty(), "{variant}");
    }
}

#[test]
fn setup_credential_whole_file_reads_reuse_existing_budget_rule() {
    let ai_path = "crates/modules/rustok-ai/src/runtime_extensions.rs";
    let installer_path = "crates/utils/rustok-installer/src/secrets.rs";
    let ai = r#"fn vault_auth(token_env: Option<String>, token_file: Option<PathBuf>) -> AiResult<VaultAuth> {
    let token = match (token_env, token_file) {
        (None, Some(path)) => Some(SecretString::from(
            std::fs::read_to_string(path).map_err(|e| AiError::InvalidConfig(e.to_string()))?.trim().to_string(),
        )),
        _ => None,
    };
    finish(token)
}
"#;
    let installer = r#"fn read_secret_file(path: &str, label: &str) -> Result<String, SecretResolutionError> {
    let value = std::fs::read_to_string(path).map_err(|e| wrap(label, e))?;
    Ok(strip_secret_newline(value))
}
fn read_dotenv_secret(reference_key: &str, label: &str) -> Result<String, SecretResolutionError> {
    let (path, key) = reference_key.split_once('#').unwrap_or((".env", reference_key));
    if path.is_empty() || key.is_empty() { return Err(bad()); }
    let contents = std::fs::read_to_string(path).map_err(|e| wrap(label, e))?;
    parse_dotenv_value(&contents, key)
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(ai_path, ai), [4]);
    assert_eq!(selected(installer_path, installer), [2, 8]);
    for source in [
        ai.replace("std::fs::read_to_string(path)", "bounded_token(path)"),
        ai.replace("(None, Some(path))", "(None, Some(other))"),
        ai.replace("vault_auth", "unrelated"),
        ai.replace("fn vault_auth", "#[cfg(test)] fn vault_auth"),
        format!("use fake::std;\n{ai}"),
        format!("use fake::std::{{self}};\n{ai}"),
        format!("mod std {{}}\n{ai}"),
    ] {
        assert!(selected(ai_path, &source).is_empty(), "{source}");
    }
    assert!(selected("src/runtime_extensions.rs", ai).is_empty());
    assert!(selected("src/secrets.rs", installer).is_empty());
    assert!(
        selected(
            installer_path,
            &installer.replace("std::fs::read_to_string(path)", "bounded_read(path)")
        )
        .is_empty()
    );
    assert_eq!(
        selected(
            installer_path,
            &installer.replace("let (path, key)", "let (other, key)")
        ),
        [2]
    );
    assert_eq!(
        selected(
            installer_path,
            &installer.replace("read_secret_file(path:", "read_secret_file(other:")
        ),
        [8]
    );
}

#[test]
fn setup_credential_dotenv_file_byte_budget_precedes_parse() {
    use std::io::Read;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("synthetic.env");
    let cap = 4096;
    let contents = format!("TOKEN=synthetic\n#{}", "x".repeat(cap));
    std::fs::write(&path, &contents).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().len() > cap);

    // Compare the real std whole-file helper with a bounded read.
    let limited = |path: &std::path::Path| -> std::io::Result<String> {
        let mut buffer = Vec::new();
        std::fs::File::open(path)?
            .take((cap + 1) as u64)
            .read_to_end(&mut buffer)?;
        if buffer.len() > cap {
            return Err(std::io::Error::other("fixture byte budget exceeded"));
        }
        String::from_utf8(buffer).map_err(std::io::Error::other)
    };
    assert!(limited(&path).is_err());
    std::fs::write(&path, "x".repeat(cap)).unwrap();
    assert_eq!(limited(&path).unwrap().len(), cap);
    std::fs::write(&path, "x".repeat(cap + 1)).unwrap();
    assert!(limited(&path).is_err());
    std::fs::write(&path, [0xff]).unwrap();
    assert!(limited(&path).is_err());
}

#[test]
fn graphql_ai_owner_error_disclosure_requires_direct_typed_service_contract() {
    let path = "crates/modules/rustok-ai/src/graphql/query.rs";
    let source = r#"use async_graphql::{Context, Error, Object, Result};
#[Object]
impl AiQuery {
    async fn ai_query(&self, ctx: &Context<'_>) -> Result<()> {
        let raw = crate::AiManagementService::list_provider_profiles(db, tenant).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        let read = crate::AiManagementService::chat_session_detail(db, tenant, id).await.map_err(|e| Error::new(e.to_string()))?;
        let safe = crate::AiManagementService::list_provider_profiles(db, tenant).await.map_err(|_| Error::new("unavailable"))?;
        let code = crate::AiManagementService::list_structured_budget_policies(db, operator).await.map_err(|e| Error::new(e.code))?;
        let unknown = crate::OtherService::list_provider_profiles(db, tenant).await.map_err(|e| Error::new(e.to_string()))?;
        let validation = crate::ProviderTargetId::new(id).map_err(|e| Error::new(e.to_string()))?;
        let arity = crate::AiManagementService::list_provider_profiles(db).await.map_err(|e| Error::new(e.to_string()))?;
        let deferred = || async { crate::AiManagementService::list_provider_profiles(db, tenant).await.map_err(|e| Error::new(e.to_string())) };
        Ok(())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [5, 6]);
    assert!(selected("src/graphql/query.rs", source).is_empty());
    assert!(selected(path, &source.replace("impl AiQuery", "impl OtherQuery")).is_empty());
    assert!(selected(path, &source.replace("#[Object]", "#[Other]")).is_empty());
    assert!(
        selected(
            path,
            &source.replace("async fn ai_query", "#[cfg(test)] async fn ai_query")
        )
        .is_empty()
    );
    assert!(selected(path, &format!("mod async_graphql {{}}\n{source}")).is_empty());

    let mutation = source.replace("AiQuery", "AiMutation");
    assert_eq!(
        selected(
            "crates/modules/rustok-ai/src/graphql/mutation.rs",
            &mutation
        ),
        [5, 6]
    );
    let subscription = source
        .replace("AiQuery", "AiSubscription")
        .replace("Object", "Subscription");
    assert_eq!(
        selected(
            "crates/modules/rustok-ai/src/graphql/subscription.rs",
            &subscription
        ),
        [5, 6]
    );
}

#[test]
fn graphql_messenger_service_error_disclosure_requires_visible_adjacent_owner() {
    let path = "crates/modules/rustok-messenger/src/graphql/query.rs";
    let source = r#"use async_graphql::{Context, FieldError, Object, Result};
use crate::services::MessengerService;
use super::runtime_data::MessengerGraphqlRuntimeData;
#[Object]
impl MessengerQuery {
    async fn list(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        let rows = service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string()))?; // report
        Ok(())
    }
    async fn overview(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        let service = if let Some(reg) = device_registry { service.with_device_keys(reg) } else { service };
        let count = service.get_overview_counts(tenant).await.map_err(|e| FieldError::new(e.to_string()))?; // report
        Ok(())
    }
    async fn pagination(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        let rows = if let Some(seq) = since_seq {
            let sync = service.fast_sync(tenant, user, request).await.map_err(|e| FieldError::new(e.to_string()))?; // report
            sync.messages
        } else {
            service.list_messages(tenant, user, query).await.map_err(|e| FieldError::new(e.to_string()))? // report
        };
        Ok(())
    }
    async fn runtime(&self, ctx: &Context<'_>) -> Result<()> {
        let runtime = ctx.data::<MessengerGraphqlRuntimeData>()?;
        let result = runtime.service.send_message(tenant, user, input).await.map_err(|e| FieldError::new(e.to_string()))?; // report
        Ok(())
    }
    async fn safe(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        let rows = service.list_conversations(tenant, user, 100, 0).await.map_err(|_| FieldError::new("unavailable"))?;
        let key = device_registry.register_device_keys(user, input).map_err(|e| FieldError::new(e.to_string()))?;
        Ok(())
    }
    async fn other(&self, ctx: &Context<'_>) -> Result<()> {
        let service = OtherService::new(db.clone(), 1);
        let rows = service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string()))?;
        Ok(())
    }
    async fn shadow(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        let rows = { let service = other; service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string()))? };
        Ok(())
    }
    async fn deferred(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        let result = || async { service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string())) };
        Ok(())
    }
    async fn intervening(&self, ctx: &Context<'_>) -> Result<()> {
        let service = MessengerService::new(db.clone(), 1);
        observe(&service);
        let rows = service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string()))?;
        Ok(())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(i, line)| line.contains("// report").then_some(i + 1))
        .collect();
    assert_eq!(selected(path, source), expected);
    assert!(selected("src/graphql/query.rs", source).is_empty());
    assert!(selected(path, &source.replace("MessengerQuery", "OtherQuery")).is_empty());
    assert_eq!(
        selected(
            path,
            &source.replace(
                "use crate::services::MessengerService;",
                "use other::MessengerService;"
            )
        )
        .len(),
        1
    );
    assert_eq!(
        selected(
            path,
            &source.replace("ctx: &Context<'_>", "ctx: &OtherContext")
        )
        .len(),
        4
    );
    assert_eq!(
        selected(
            path,
            &source.replace(
                "service.with_device_keys(reg)",
                "other.with_device_keys(reg)"
            )
        )
        .len(),
        4
    );
    assert_eq!(selected(path, &source.replace("let rows = service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string()))?; // report", "let rows = service.list_conversations(tenant, user, 100).await.map_err(|e| FieldError::new(e.to_string()))?;")).len(), 4);
    let mutation = source.replace("MessengerQuery", "MessengerMutation");
    assert_eq!(
        selected(
            "crates/modules/rustok-messenger/src/graphql/mutation.rs",
            &mutation
        ),
        expected
    );
}

#[test]
fn graphql_pages_generic_failure_code_does_not_redact_typed_owner_error() {
    let path = "crates/modules/rustok-pages/src/graphql/mutation.rs";
    let source = r#"use async_graphql::ErrorExtensions;
use crate::PagesError;
fn map_pages_error(error: PagesError) -> async_graphql::Error {
    let code = match &error {
        PagesError::PageNotFound(_) => "PAGE_NOT_FOUND",
        PagesError::Validation(_) => "PAGE_INVALID",
        _ => "PAGES_OPERATION_FAILED",
    };
    async_graphql::Error::new(error.to_string()).extend_with(|_, ext| {
        ext.set("code", code);
    })
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .collect::<Vec<_>>()
    };
    let findings = selected(path, source);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 9);
    assert!(
        findings[0]
            .message
            .contains("generic operation-failed code")
    );
    assert_eq!(
        selected(
            "crates/modules/rustok-pages/src/graphql/starters.rs",
            &source.replace("map_pages_error", "starter_error")
        )
        .len(),
        1
    );
    assert_eq!(
        selected(
            path,
            &source
                .replace("use crate::PagesError;\n", "")
                .replace("error: PagesError", "error: crate::PagesError")
        )
        .len(),
        1
    );

    for changed in [
        source.replace("use crate::PagesError", "use other::PagesError"),
        source.replace("PagesError", "OtherError"),
        source.replace("map_pages_error", "unknown_error"),
        source.replace("\"PAGES_OPERATION_FAILED\"", "\"UNKNOWN\""),
        source.replace("_ =>", "_ if condition =>"),
        source.replace("error.to_string()", "\"Page operation unavailable\""),
        source.replace("ext.set(\"code\", code)", "ext.set(\"code\", other_code)"),
        source.replace(
            "use async_graphql::ErrorExtensions;",
            "use other::ErrorExtensions;",
        ),
    ] {
        assert!(selected(path, &changed).is_empty(), "{changed}");
    }
    assert!(selected("crates/other/src/graphql/mutation.rs", source).is_empty());
    assert!(selected("crates/modules/rustok-pages/src/graphql/query.rs", source).is_empty());
}

#[test]
fn graphql_alloy_storage_error_disclosure_requires_scoped_runtime_binding() {
    let path = "crates/modules/alloy/src/graphql/query.rs";
    let source = r#"use async_graphql::{Context, Object, Result};
use super::runtime_from_graphql_ctx;
#[Object]
impl AlloyQuery {
    async fn query(&self, ctx: &Context<'_>) -> Result<()> {
        let state = runtime_from_graphql_ctx(ctx)?;
        let rows = state.storage.find_paginated(query, 0, 10).await.map_err(|e| async_graphql::Error::new(e.to_string()))?; // report
        let reviews = state.storage.list_reviews(id, rev).await.map(|rows| rows).map_err(|e| async_graphql::Error::new(e.to_string()))?; // report
        let items = match id {
            Some(id) => state.execution_log.list_for_script_for_tenant(id, tenant, limit).await,
            None => state.execution_log.list_recent_for_tenant(tenant, limit).await,
        }.map_err(|e| async_graphql::Error::new(e.to_string()))?; // report
        match state.storage.get(id).await {
            Ok(_) => Ok(()),
            Err(error) => Err(async_graphql::Error::new(error.to_string())), // report
        }
    }
    async fn controls(&self, ctx: &Context<'_>) -> Result<()> {
        let state = runtime_from_graphql_ctx(ctx)?;
        let safe = state.storage.get(id).await.map_err(|_| async_graphql::Error::new("unavailable"))?;
        let unknown = state.storage.custom_lookup(id).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        let authoring = AlloyAuthoringService::from_scoped(state.clone());
        let result = authoring.create_script_from(origin, actor, input).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        let other = state.other.get(id).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        let deferred = || async { state.storage.get(id).await.map_err(|e| async_graphql::Error::new(e.to_string())) };
        let mixed = match id {
            Some(id) => state.execution_log.list_for_script_for_tenant(id, tenant, limit).await,
            None => other_repo.list().await,
        }.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        Ok(())
    }
    async fn shadowed(&self, ctx: &Context<'_>) -> Result<()> {
        let state = runtime_from_graphql_ctx(ctx)?;
        let state = other;
        let value = state.storage.get(id).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        Ok(())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(i, line)| line.contains("// report").then_some(i + 1))
        .collect();
    assert_eq!(selected(path, source), expected);
    assert!(selected("src/graphql/query.rs", source).is_empty());
    assert!(
        selected(
            path,
            &source.replace(
                "use super::runtime_from_graphql_ctx",
                "use other::runtime_from_graphql_ctx"
            )
        )
        .is_empty()
    );
    assert!(selected(path, &source.replace("impl AlloyQuery", "impl Other")).is_empty());
    assert!(
        selected(
            path,
            &source.replace("ctx: &Context<'_>", "ctx: &OtherContext")
        )
        .is_empty()
    );
    assert!(
        selected(
            path,
            &source.replace(
                "let state = runtime_from_graphql_ctx(ctx)?;",
                "let state = runtime_from_graphql_ctx(other)?;"
            )
        )
        .is_empty()
    );
    let mutation = source.replace("AlloyQuery", "AlloyMutation");
    assert_eq!(
        selected("crates/modules/alloy/src/graphql/mutation.rs", &mutation),
        expected
    );
}

#[test]
fn secret_debug_installer_plaintext_variant_and_seed_ports_are_distinct() {
    let secret = "crates/utils/rustok-installer/src/secrets.rs";
    let seed = "crates/utils/rustok-installer/src/seed.rs";
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-DEBUG-CONFIG-SECRET-REDACTION")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    let derived = r#"#[derive(Debug)]
enum SecretValue { Plaintext { value: String }, Reference { reference: SecretRef } }
#[derive(Debug)]
struct SecretRef { backend: String, key: String }
#[derive(Debug)]
struct InstallPlan { password: SecretValue }
"#;
    assert_eq!(selected(secret, derived), [1]);
    let raw = r#"enum SecretValue { Plaintext { value: String }, Reference { reference: SecretRef } }
impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plaintext { value: raw } => f.debug_struct("Plaintext").field("value_configured", raw).finish(),
            Self::Reference { reference } => f.debug_struct("Reference").field("reference", reference).finish(),
        }
    }
}
"#;
    assert_eq!(selected(secret, raw), [5]);
    for clean in [
        raw.replace(
            ".field(\"value_configured\", raw)",
            ".field(\"value_configured\", &!raw.is_empty())",
        ),
        derived.replace(
            "Plaintext { value: String }",
            "Plaintext { value: SecretString }",
        ),
        derived.replace(
            "Plaintext { value: String }",
            "ReferenceOnly { value: String }",
        ),
        derived.replace("enum SecretValue", "#[cfg(test)] enum SecretValue"),
        derived.replace("value: String", "#[cfg(test)] value: String"),
    ] {
        assert!(selected(secret, &clean).is_empty(), "{clean}");
    }
    assert!(selected("other/src/secrets.rs", derived).is_empty());

    let safe_seed = r#"struct SeedUserRequest { password: String }
struct SeedExecutionRequest { demo_customer_password: Option<String> }
impl std::fmt::Debug for SeedUserRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeedUserRequest").field("password", &"[REDACTED]").finish()
    }
}
impl std::fmt::Debug for SeedExecutionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeedExecutionRequest").field("demo_customer_password", &self.demo_customer_password.as_ref().map(|_| "[REDACTED]")).finish()
    }
}
"#;
    assert!(selected(seed, safe_seed).is_empty());
    assert_eq!(
        selected(
            seed,
            &safe_seed
                .replace("&\"[REDACTED]\"", "&self.password")
                .replace(
                    "&self.demo_customer_password.as_ref().map(|_| \"[REDACTED]\")",
                    "&self.demo_customer_password"
                )
        ),
        [5, 10]
    );
    assert_eq!(
        selected(
            seed,
            "#[derive(Debug)] struct SeedUserRequest { password: String }\n#[derive(Debug)] struct SeedExecutionRequest { demo_customer_password: Option<String> }"
        ),
        [1, 2]
    );
}

#[test]
fn secret_debug_auth_client_credential_boundaries_preserve_redaction_controls() {
    let admin = "crates/modules/rustok-auth/admin/src/core.rs";
    let cookie = "crates/modules/rustok-auth/ui/src/transport/cookie_adapter.rs";
    let models = "crates/modules/rustok-auth/admin/src/model.rs";
    let transport = "crates/modules/rustok-auth/admin/src/transport/mod.rs";
    let session = "crates/ui/rustok-ui-auth/src/lib.rs";
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-DEBUG-CONFIG-SECRET-REDACTION")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    let requests = r#"#[derive(Debug)] struct LoginRequest { email: String, password: String }
#[derive(Debug)] struct RegisterRequest { password: String, name: Option<String> }
#[derive(Debug)] struct PasswordResetRequest { email: String }
#[derive(Debug)] struct ChangePasswordRequest { token: String, current_password: String, new_password: String }
struct PasswordConfirmationInput { token: String, password: String }
struct EmailChangeRequest { current_password: String }
#[derive(Debug)] struct OtherRequest { password: String }
#[derive(Debug)] struct LoginRequestWrapped { password: SecretString }
"#;
    assert_eq!(selected(admin, requests), [1, 2, 3, 4]);
    assert!(selected("src/core.rs", requests).is_empty());
    assert_eq!(
        selected(
            admin,
            &requests
                .replace(
                    "struct PasswordConfirmationInput",
                    "#[derive(Debug)] struct PasswordConfirmationInput"
                )
                .replace(
                    "struct EmailChangeRequest",
                    "#[derive(Debug)] struct EmailChangeRequest"
                )
        ),
        [1, 2, 3, 4, 5, 6]
    );

    let raw_cookie = r#"#[derive(Debug)] struct CookieSessionResponse { access_token: String, expires_in: u64 }
#[derive(Debug)] struct CookieUserInfo { email: String }
"#;
    assert_eq!(selected(cookie, raw_cookie), [1]);
    assert!(selected(admin, raw_cookie).is_empty());
    let custom_cookie = r#"struct CookieSessionResponse { access_token: String, expires_in: u64 }
impl std::fmt::Debug for CookieSessionResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieSessionResponse").field("token_available", &self.access_token).finish()
    }
}
"#;
    assert_eq!(selected(cookie, custom_cookie), [4]);
    assert!(
        selected(
            cookie,
            &custom_cookie.replace("&self.access_token", "&!self.access_token.is_empty()")
        )
        .is_empty()
    );

    let auth_models = r#"struct CreateUserInput { password: String }
struct IssuedUserInvite { token: String }
impl std::fmt::Debug for CreateUserInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateUserInput").field("password", &"<redacted>").finish()
    }
}
impl std::fmt::Debug for IssuedUserInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedUserInvite").field("token", &"<redacted>").finish()
    }
}
"#;
    assert!(selected(models, auth_models).is_empty());
    assert_eq!(
        selected(
            models,
            &auth_models
                .replace(
                    "field(\"password\", &\"<redacted>\")",
                    "field(\"password\", &self.password)"
                )
                .replace(
                    "field(\"token\", &\"<redacted>\")",
                    "field(\"token\", &self.token)"
                )
        ),
        [5, 10]
    );
    let safe_session = r#"struct AuthSession { token: String }
impl std::fmt::Debug for AuthSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthSession").field("token", &"<redacted>").finish()
    }
}
"#;
    assert!(selected(session, safe_session).is_empty());
    assert_eq!(
        selected(
            session,
            &safe_session.replace("&\"<redacted>\"", "&self.token")
        ),
        [4]
    );
    let safe_context = safe_session
        .replace("AuthSession", "ApiRequestContext")
        .replace("token: String", "token: Option<String>");
    assert!(selected(transport, &safe_context).is_empty());
    assert_eq!(
        selected(
            transport,
            &safe_context.replace("&\"<redacted>\"", "&self.token")
        ),
        [4]
    );
}

#[test]
fn secret_debug_siem_webhook_credentials_are_owner_bound() {
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-DEBUG-CONFIG-SECRET-REDACTION")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    let derived = r#"use std::collections::HashMap;
#[derive(Debug)] struct SiemWebhookConfig { url: String, auth_header: Option<String>, extra_headers: HashMap<String, String>, timeout_secs: u64 }
#[derive(Debug)] enum SiemConfig { Webhook(SiemWebhookConfig) }
#[derive(Debug)] struct OtherWebhook { extra_headers: HashMap<String, String> }
"#;
    assert_eq!(selected(path, derived), [2]);
    assert!(selected("src/security/audit.rs", derived).is_empty());
    for field in [
        "url: String",
        "auth_header: Option<String>",
        "extra_headers: HashMap<String, String>",
        "extra_headers: std::collections::HashMap<String, String>",
    ] {
        assert_eq!(
            selected(
                path,
                &format!("#[derive(Debug)] struct SiemWebhookConfig {{ {field} }}")
            ),
            [1]
        );
    }
    for field in [
        "url: SecretUrl",
        "auth_header: Option<SecretString>",
        "extra_headers: HashMap<String, SecretString>",
        "extra_headers: HashMap<String, String, CustomHasher>",
        "extra_headers: RedactedHeaders",
        "metadata: HashMap<String, String>",
        "batch_size: usize",
    ] {
        assert!(
            selected(
                path,
                &format!("#[derive(Debug)] struct SiemWebhookConfig {{ {field} }}")
            )
            .is_empty()
        );
    }
    assert!(
        selected(
            "crates/modules/rustok-iggy/src/config.rs",
            "#[derive(Debug)] struct BundledConfig { environment: HashMap<String, String> }"
        )
        .is_empty()
    );
    let custom = r#"struct SiemWebhookConfig { url: String, auth_header: Option<String>, extra_headers: std::collections::HashMap<String, String>, batch_size: usize }
impl std::fmt::Debug for SiemWebhookConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SiemWebhookConfig")
            .field("url_configured", &!self.url.is_empty())
            .field("auth_configured", &self.auth_header.is_some())
            .field("extra_header_count", &self.extra_headers.len())
            .field("batch_size", &self.batch_size)
            .finish()
    }
}
"#;
    assert!(selected(path, custom).is_empty());
    assert_eq!(
        selected(
            path,
            &custom
                .replace("&!self.url.is_empty()", "&self.url")
                .replace("&self.auth_header.is_some()", "&self.auth_header")
                .replace("&self.extra_headers.len()", "&self.extra_headers")
        ),
        [5, 6, 7]
    );
    assert!(
        selected(
            path,
            &derived.replace(
                "#[derive(Debug)] struct SiemWebhookConfig",
                "#[cfg(test)] #[derive(Debug)] struct SiemWebhookConfig"
            )
        )
        .is_empty()
    );
}

#[test]
fn host_deployment_yaml_whole_file_read_requires_visible_owner_chain() {
    let path = "apps/server/src/host.rs";
    let source = r#"use tokio::io::AsyncReadExt;
async fn load_config() -> Result<HostConfig> {
    let environment = resolve_environment()?;
    let config_dir = resolve_config_dir()?;
    let path = config_dir.join(format!("{environment}.yaml"));
    let raw = tokio::fs::read_to_string(&path).await.map_err(|e| wrap(e))?;
    parse_host_config(&raw, &path)
}
async fn read_jwt_keyring_file(path: &Path) -> Result<Vec<u8>> {
    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take((MAX + 1) as u64).read_to_end(&mut bytes).await?;
    if bytes.len() > MAX { return Err(too_large()); }
    Ok(bytes)
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [6]);
    assert!(selected("src/host.rs", source).is_empty());
    for variant in [
        source.replace(
            "tokio::fs::read_to_string(&path)",
            "read_bounded_yaml(&path)",
        ),
        source.replace(
            "tokio::fs::read_to_string(&path)",
            "tokio::fs::read_to_string(&other)",
        ),
        source.replace(
            "parse_host_config(&raw, &path)",
            "parse_host_config(&other, &path)",
        ),
        source.replace(
            "parse_host_config(&raw, &path)",
            "parse_host_config(&raw, &other)",
        ),
        source.replace(
            "parse_host_config(&raw, &path)",
            "parse_config(&raw, &path)",
        ),
        source.replace("{environment}.yaml", "{environment}.toml"),
        source.replace("let path = config_dir.join", "let path = other_dir.join"),
        source.replace("async fn load_config()", "async fn load_other()"),
        source.replace(
            "async fn load_config()",
            "#[cfg(test)] async fn load_config()",
        ),
        source.replace("async fn load_config()", "async fn load_config<T>()"),
        source.replace(
            "async fn load_config()",
            "async fn load_config(path: PathBuf)",
        ),
        source.replace("let raw =", "let mut raw ="),
        source.replace("let raw =", "use fake as tokio;\n    let raw ="),
        source.replace("let raw =", "let path = other_path;\n    let raw ="),
        format!("mod tokio {{}}\n{source}"),
        format!("use fake::tokio::{{self}};\n{source}"),
        format!("use fake as tokio;\n{source}"),
    ] {
        assert!(selected(path, &variant).is_empty(), "{variant}");
    }
}

#[test]
fn server_manifest_read_budgets_are_limited_to_canonical_readers() {
    let manager_path = "apps/server/src/modules/manifest/mod.rs";
    let core_path = "apps/server/src/modules/manifest/corequisites.rs";
    let validation_path = "apps/server/src/modules/manifest/validation.rs";
    let manager = r#"pub use plans::*;
pub use types::*;
pub use validation::*;
struct ManifestManager;
impl ManifestManager {
    fn read_module_package_manifest(path: impl AsRef<Path>) -> Result<ModulePackageManifest, ManifestError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|e| wrap(e))?;
        toml::from_str(&raw).map_err(|e| wrap(e))
    }
    fn load_from_path(path: impl AsRef<Path>) -> Result<ModulesManifest, ManifestError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|e| wrap(e))?;
        toml::from_str(&raw).map_err(|e| wrap(e))
    }
    async fn load_from_path_async(path: impl AsRef<Path>) -> Result<ModulesManifest, ManifestError> {
        let path = path.as_ref();
        let raw = tokio::fs::read_to_string(path).await.map_err(|e| wrap(e))?;
        toml::from_str(&raw).map_err(|e| wrap(e))
    }
    fn elsewhere(path: impl AsRef<Path>) -> Result<ModulesManifest, ManifestError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|e| wrap(e))?;
        toml::from_str(&raw).map_err(|e| wrap(e))
    }
}
"#;
    let core = r#"fn load_package_corequisites(spec: &ManifestModuleSpec) -> Result<Map, ManifestError> {
    let Some(path) = module_package_manifest_path(spec) else { return Ok(empty()); };
    if !path.exists() { return Ok(empty()); }
    let raw = std::fs::read_to_string(&path).map_err(|e| wrap(e))?;
    rustok_manifest::parse_package_corequisites(&raw).map_err(|e| wrap(e))
}
"#;
    let validation = r#"use super::types::*;
fn module_package_ui_surface_flags(spec: &ManifestModuleSpec) -> Result<ModuleUiSurfaceFlags, ManifestError> {
    let Some(path) = module_package_manifest_path(spec) else { return Ok(empty()); };
    if !path.exists() { return Ok(empty()); }
    let raw = std::fs::read_to_string(&path).map_err(|e| wrap(e))?;
    let package_manifest: ModulePackageManifest = toml::from_str(&raw).map_err(|e| wrap(e))?;
    Ok(flags(package_manifest))
}
fn apply_module_package_manifest_inner(slug: &str, spec: &ManifestModuleSpec, required: bool) -> Result<ManifestModuleSpec, ManifestError> {
    let Some(path) = module_package_manifest_path(spec) else { return missing(required); };
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => { return missing(required); }
        Err(error) => { return Err(wrap(error)); }
    };
    let package_manifest: ModulePackageManifest = toml::from_str(&raw).map_err(|e| wrap(e))?;
    merge(spec, package_manifest)
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(manager_path, manager), [8, 13, 18]);
    assert_eq!(selected(core_path, core), [4]);
    assert_eq!(selected(validation_path, validation), [5, 11]);
    for (path, source) in [
        (manager_path, manager),
        (core_path, core),
        (validation_path, validation),
    ] {
        assert!(selected("src/manifest.rs", source).is_empty());
        for variant in [
            source
                .replace("std::fs::read_to_string", "bounded_read")
                .replace("tokio::fs::read_to_string", "bounded_read_async"),
            source
                .replace("read_to_string(path)", "read_to_string(other)")
                .replace("read_to_string(&path)", "read_to_string(&other)"),
            source
                .replace("from_str(&raw)", "from_str(&other)")
                .replace(
                    "parse_package_corequisites(&raw)",
                    "parse_package_corequisites(&other)",
                ),
            format!("use unknown::*;\n{source}"),
            format!("use fake::std::{{self}};\n{source}"),
            format!("mod tokio {{}}\n{source}"),
            source.replace("let raw =", "use fake as std;\n        let raw ="),
        ] {
            assert!(selected(path, &variant).is_empty(), "{variant}");
        }
    }
    assert!(
        selected(
            manager_path,
            &manager.replace("impl ManifestManager", "impl Other")
        )
        .is_empty()
    );
    assert!(
        selected(
            core_path,
            &core.replace(
                "module_package_manifest_path(spec)",
                "module_package_manifest_path(other)"
            )
        )
        .is_empty()
    );
    assert_eq!(
        selected(
            validation_path,
            &validation.replace("Ok(raw) => raw", "Ok(raw) => redact(raw)")
        ),
        [5]
    );
    assert_eq!(
        selected(
            validation_path,
            &validation.replace(
                "let package_manifest: ModulePackageManifest",
                "let package_manifest: OtherManifest"
            )
        ),
        Vec::<usize>::new()
    );
    assert_eq!(
        selected(
            manager_path,
            &manager.replace(
                "async fn load_from_path_async",
                "#[cfg(test)] async fn load_from_path_async"
            )
        ),
        [8, 13]
    );
}

#[test]
fn file_type_regular_file_guard_does_not_bound_whole_file_read() {
    let source = r#"use std::fs;
fn read_retained_packet(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink()
        || metadata.len() == 0 || metadata.len() > MAX_ACCEPTANCE_PACKET_BYTES {
        return Err(Error::Invalid);
    }
    let bytes = fs::read(path).map_err(error)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_ACCEPTANCE_PACKET_BYTES { return Err(Error::Invalid); }
    Ok(bytes)
}
"#;
    let selected = |source: &str| {
        rustok_doctor::scan_source(Path::new("src/provider_health_binding.rs"), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-FULL-STREAM-BUFFER")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(source), [8]);
    assert_eq!(selected(&source.replace("fs::", "std::fs::")), [8]);
    let async_source = source
        .replace("fn read_retained_packet", "async fn read_retained_packet")
        .replace(
            "fs::symlink_metadata(path).map_err",
            "tokio::fs::symlink_metadata(path).await.map_err",
        )
        .replace(
            "fs::read(path).map_err",
            "tokio::fs::read(path).await.map_err",
        );
    assert_eq!(selected(&async_source), [8]);

    for clean in [
        source.replace("!metadata.file_type().is_file()", "!other.file_type().is_file()"),
        source.replace("!metadata.file_type().is_file()", "!metadata.file_type().is_dir()"),
        source.replace("!metadata.file_type().is_file()", "!check(metadata.file_type())"),
        source.replace(" || metadata.len() > MAX_ACCEPTANCE_PACKET_BYTES", ""),
        source.replace("fs::read(path)", "fs::read(other)"),
        source.replace("let bytes = fs::read", "use custom::fs; let bytes = fs::read"),
        source.replace("use std::fs", "use custom::fs"),
        source.replace("fs::read(path).map_err(error)?", "read_bounded(path, MAX_ACCEPTANCE_PACKET_BYTES)?"),
        source.replace("let bytes = fs::read(path).map_err(error)?;",
            "let file = fs::File::open(path).map_err(error)?; let mut bytes = Vec::new(); file.take(MAX_ACCEPTANCE_PACKET_BYTES + 1).read_to_end(&mut bytes).map_err(error)?;"),
    ] {
        assert!(selected(&clean).is_empty(), "{clean}");
    }
}

#[test]
fn graphql_ai_assignment_join_only_reviews_adjacent_raw_result() {
    let path = "crates/modules/rustok-ai/src/graphql/query.rs";
    let source = r#"use async_graphql::{Context, Error, Object, Result};
#[Object]
impl AiQuery {
    async fn ai_agent_model_assignments(&self, ctx: &Context<'_>, agent_principal_id: Option<Uuid>) -> Result<Vec<Assignment>> {
        let assignments = match agent_principal_id {
            Some(agent_principal_id) => { crate::AiManagementService::list_agent_model_assignments(db, tenant, agent_principal_id).await }
            None => { crate::AiManagementService::list_tenant_agent_model_assignments(db, tenant).await }
        };
        Ok(assignments
            .map_err(|error| async_graphql::Error::new(error.to_string()))?
            .into_iter().map(Into::into).collect())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [10]);
    assert_eq!(
        selected(
            path,
            &source.replace("async_graphql::Error::new", "Error::new")
        ),
        [10]
    );
    assert!(selected("src/graphql/query.rs", source).is_empty());
    for clean in [
        source.replace("impl AiQuery", "impl OtherQuery"),
        source.replace("#[Object]", "#[Other]"),
        source.replace("async fn ai_agent_model_assignments", "async fn unrelated"),
        source.replace("async fn ai_agent_model_assignments", "#[cfg(test)] async fn ai_agent_model_assignments"),
        source.replace("ctx: &Context<'_>", "ctx: &OtherContext<'_>"),
        source.replace("match agent_principal_id", "match other_id"),
        source.replace("Some(agent_principal_id)", "Some(other)"),
        source.replace("tenant, agent_principal_id", "tenant, other"),
        source.replace("Some(agent_principal_id) =>", "Some(agent_principal_id) if checked() =>"),
        source.replace("list_tenant_agent_model_assignments(db, tenant)", "list_tenant_agent_model_assignments(db)"),
        source.replace("list_tenant_agent_model_assignments", "list_provider_profiles"),
        source.replace("crate::AiManagementService::list_tenant_agent_model_assignments", "crate::OtherService::list_tenant_agent_model_assignments"),
        source.replace("None => { crate::AiManagementService::list_tenant_agent_model_assignments(db, tenant).await }", "None => unknown()"),
        source.replace("None => { crate::AiManagementService::list_tenant_agent_model_assignments(db, tenant).await }", "None => { audit(); crate::AiManagementService::list_tenant_agent_model_assignments(db, tenant).await }"),
        source.replace("let assignments =", "let mut assignments ="),
        source.replace("Ok(assignments", "let assignments = other_result; Ok(assignments"),
        source.replace("Ok(assignments", "audit(); Ok(assignments"),
        source.replace("Ok(assignments", "Ok(other_result"),
        source.replace("Ok(assignments", "Ok(async { assignments").replace(".collect())", ".collect() }.await)"),
        source.replace("error.to_string()", "\"assignments unavailable\""),
        source.replace("error.to_string()", "error.code"),
        source.replace("error.to_string()", "redact(error)"),
        format!("mod async_graphql {{}}\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn graphql_newsletter_error_disclosure_requires_typed_runtime_and_direct_service() {
    let query = "crates/modules/rustok-newsletter/src/graphql/query.rs";
    let mutation = "crates/modules/rustok-newsletter/src/graphql/mutation.rs";
    let source = r#"use async_graphql::*;
use crate::NewsletterGraphqlRuntimeData;
use crate::graphql::types::*;
use crate::services::{CampaignService, SubscriberService};
#[Object]
impl NewsletterQuery {
    async fn subscriber(&self, ctx: &Context<'_>) -> Result<GqlSubscriber> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let tenant = tenant(ctx)?;
        let service = SubscriberService::new(runtime.db.clone());
        let response = service.get(tenant, id).await.map_err(|e| Error::new(e.to_string()))?;
        Ok(response.into())
    }
    async fn campaign(&self, ctx: &Context<'_>) -> Result<GqlCampaign> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let tenant = tenant(ctx)?;
        let service = CampaignService::new(runtime.db.clone());
        let response = service.list(tenant, query).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        Ok(response.into())
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(query, source), [11, 18]);
    assert_eq!(
        selected(
            mutation,
            &source.replace("NewsletterQuery", "NewsletterMutation")
        ),
        [11, 18]
    );
    assert!(selected("src/graphql/query.rs", source).is_empty());
    for clean in [
        source.replace("impl NewsletterQuery", "impl OtherQuery"),
        source.replace("#[Object]", "#[Other]"),
        source.replace("ctx: &Context<'_>", "ctx: &OtherContext<'_>"),
        source.replace("Arc<NewsletterGraphqlRuntimeData>", "Arc<OtherRuntime>"),
        source.replace(
            "crate::NewsletterGraphqlRuntimeData",
            "other::NewsletterGraphqlRuntimeData",
        ),
        source.replace("crate::services", "other::services"),
        source.replace("runtime.db.clone()", "other.db.clone()"),
        source.replace(
            "let tenant = tenant(ctx)?;",
            "let runtime = unknown(); let tenant = tenant(ctx)?;",
        ),
        source.replace("let response =", "audit(); let response ="),
        source.replace(
            "let response =",
            "let service = another_service(); let response =",
        ),
        source
            .replace("service.get(tenant, id)", "service.get(tenant)")
            .replace("service.list(tenant, query)", "service.list(tenant)"),
        source
            .replace("service.get", "unknown.get")
            .replace("service.list", "unknown.list"),
        source
            .replace("service.get", "service.other")
            .replace("service.list", "service.other"),
        source.replace("e.to_string()", "\"unavailable\""),
        source.replace("e.to_string()", "e.code"),
        source
            .replace("let response = service", "let response = async { service")
            .replace(
                "))?;\n        Ok(response.into())",
                "))? }.await;\n        Ok(response.into())",
            ),
        format!("use other::*;\n{source}"),
        format!("use other::Error;\n{source}"),
        format!("mod async_graphql {{}}\n{source}"),
        source.replace("use async_graphql::*", "use unknown::*"),
    ] {
        assert!(selected(query, &clean).is_empty(), "{clean}");
    }

    let confirmation = r#"use async_graphql::*;
use crate::NewsletterGraphqlRuntimeData;
use crate::services::SubscriberService;
#[Object]
impl NewsletterMutation {
    async fn newsletter_confirm_subscription(&self, ctx: &Context<'_>) -> Result<bool> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let service = SubscriberService::new(runtime.db.clone());
        service.confirm(tenant, id, token).await.map_err(|error| match error {
            crate::NewsletterError::InvalidConfirmation => Error::new(error.to_string()),
            _ => Error::new("temporarily unavailable")
        })?;
        Ok(true)
    }
}
"#;
    assert!(selected(mutation, confirmation).is_empty());
    let raw_confirmation = confirmation.replace("match error {\n            crate::NewsletterError::InvalidConfirmation => Error::new(error.to_string()),\n            _ => Error::new(\"temporarily unavailable\")\n        }", "Error::new(error.to_string())");
    assert_eq!(selected(mutation, &raw_confirmation), [9]);
}

#[test]
fn graphql_pages_authoring_errors_require_selected_typed_services() {
    let scenario_path = "crates/modules/rustok-pages/src/graphql/scenario_baseline.rs";
    let template_path = "crates/modules/rustok-pages/src/graphql/templates.rs";
    let symbol_path = "crates/modules/rustok-pages/src/graphql/symbols.rs";
    let direct = r#"use async_graphql::{Context, Object, Result};
use sea_orm::DatabaseConnection;
use crate::PageTemplateService;
#[Object]
impl PageTemplateQuery {
    async fn preview(&self, ctx: &Context<'_>) -> Result<String> {
        let project = PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .preview_document(tenant, security, key, locale, document).await
            .map_err(|err| async_graphql::Error::new(err.to_string()))?;
        serde_json::to_string(&project).map_err(|err| async_graphql::Error::new(err.to_string()))
    }
    async fn list(&self, ctx: &Context<'_>) -> Result<Vec<Template>> {
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .list(tenant, security, locale).await.map(|rows| rows.into_iter().map(Into::into).collect())
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }
    async fn safe(&self, ctx: &Context<'_>) -> Result<Vec<Template>> {
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .list(tenant, security, locale).await.map_err(|_| async_graphql::Error::new("unavailable"))
    }
}
"#;
    let scenario = r#"use async_graphql::{Context, Object, Result};
use sea_orm::DatabaseConnection;
use crate::PageBuilderScenarioBaselineService;
#[Object]
impl PageBuilderScenarioBaselineQuery {
    async fn status(&self, ctx: &Context<'_>) -> Result<Status> {
        let db = ctx.data::<DatabaseConnection>()?;
        let service = PageBuilderScenarioBaselineService::new(db.clone());
        let record = service.get_record(tenant, security, page).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        if record.is_none() { return Ok(empty()); }
        let evaluation = service.evaluate_publish(tenant, page).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;
        Ok(status(evaluation, record))
    }
    async fn delete(&self, ctx: &Context<'_>) -> Result<bool> {
        let db = ctx.data::<DatabaseConnection>()?;
        PageBuilderScenarioBaselineService::new(db.clone()).delete_if_current(tenant, security, page, hash).await
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(template_path, direct), [9, 15]);
    let symbol = direct
        .replace("PageTemplateService", "SiteSymbolService")
        .replace("PageTemplateQuery", "SiteSymbolQuery");
    assert_eq!(selected(symbol_path, &symbol), [15]);
    assert_eq!(selected(scenario_path, scenario), [9, 11, 17]);
    assert_eq!(
        selected(
            scenario_path,
            &scenario.replace(
                "PageBuilderScenarioBaselineQuery",
                "PageBuilderScenarioBaselineMutation"
            )
        ),
        [9, 11, 17]
    );
    assert!(selected("src/graphql/templates.rs", direct).is_empty());
    for clean in [
        direct.replace("impl PageTemplateQuery", "impl OtherQuery"),
        direct.replace(
            "use crate::PageTemplateService",
            "use other::PageTemplateService",
        ),
        direct.replace(
            "use sea_orm::DatabaseConnection",
            "use other::DatabaseConnection",
        ),
        direct.replace(
            "ctx.data::<DatabaseConnection>()?",
            "ctx.data::<OtherConnection>()?",
        ),
        direct.replace(
            "ctx.data::<DatabaseConnection>()?",
            "other.data::<DatabaseConnection>()?",
        ),
        direct.replace("ctx: &Context<'_>", "ctx: &OtherContext<'_>"),
        direct
            .replace(
                ".preview_document(tenant, security, key, locale, document)",
                ".preview_document(tenant, key, locale, document)",
            )
            .replace(".list(tenant, security, locale)", ".list(tenant, locale)"),
        direct
            .replace(".preview_document", ".unknown")
            .replace(".list(", ".unknown("),
        direct.replace("err.to_string()", "\"safe\""),
        direct.replace("err.to_string()", "redact(err)"),
        format!("use other::*;\n{direct}"),
        format!("mod async_graphql {{}}\n{direct}"),
    ] {
        assert!(selected(template_path, &clean).is_empty(), "{clean}");
    }
    assert!(
        selected(
            scenario_path,
            &scenario.replace(
                "let db = ctx.data::<DatabaseConnection>()?",
                "let db = unknown()"
            )
        )
        .is_empty()
    );
    assert_eq!(
        selected(
            scenario_path,
            &scenario.replace(
                "let evaluation =",
                "let service = other(); let evaluation ="
            )
        ),
        [17]
    );
    assert_eq!(selected(scenario_path, &scenario.replace("let evaluation = service.evaluate_publish(tenant, page).await.map_err(|e| async_graphql::Error::new(e.to_string()))?;", "let evaluation = async { service.evaluate_publish(tenant, page).await.map_err(|e| async_graphql::Error::new(e.to_string()))? }.await;")), [9, 17]);
}

#[test]
fn graphql_pages_query_reads_require_owned_database_and_bus() {
    let path = "crates/modules/rustok-pages/src/graphql/query.rs";
    let source = r#"use async_graphql::{Context, Object, Result};
use sea_orm::DatabaseConnection;
use rustok_core::events::TransactionalEventBus;
use crate::{PageService, PageBuilderArtifactService};
use super::types::*;
#[Object(name = "PagesDomainQuery")]
impl PagesQuery {
    async fn page(&self, ctx: &Context<'_>) -> Result<Option<Page>> {
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let service = PageService::new(db.clone(), event_bus.clone());
        let page = match service.get_with_locale_fallback(tenant, security, id, locale, fallback).await {
            Ok(page) => page,
            Err(crate::PagesError::PageNotFound(_)) => return Ok(None),
            Err(crate::PagesError::Forbidden(_)) if public(ctx) => return Ok(None),
            Err(error) => return Err(async_graphql::Error::new(error.to_string())), // report
        };
        Ok(Some(page))
    }
    async fn page_by_slug(&self, ctx: &Context<'_>) -> Result<Option<Page>> {
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let service = PageService::new(db.clone(), event_bus.clone());
        let page = if can_read_non_public_pages(&security) {
            service.get_by_slug_with_locale_fallback(tenant, security, locale, slug, fallback).await
        } else {
            let channel_slug = public_channel_slug(ctx);
            service.get_public_by_slug_with_locale_fallback(tenant, security, locale, slug, fallback, channel_slug.as_deref()).await
        }.map_err(|err| async_graphql::Error::new(err.to_string()))?; // report
        Ok(page)
    }
    async fn pages(&self, ctx: &Context<'_>) -> Result<List> {
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let service = PageService::new(db.clone(), event_bus.clone());
        let started = Instant::now();
        let rows = service.list(tenant, security, filter).await.map_err(|err| async_graphql::Error::new(err.to_string()))?; // report
        Ok(rows)
    }
    async fn history(&self, ctx: &Context<'_>) -> Result<Vec<Revision>> {
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        PageService::new(db.clone(), event_bus.clone()).body_revision_history(tenant, security, id, locale).await
            .map(|rows| rows.into_iter().map(Into::into).collect())
            .map_err(|err| async_graphql::Error::new(err.to_string())) // report
    }
}
async fn list_public_visible_pages(db: &DatabaseConnection, event_bus: &TransactionalEventBus, tenant: Uuid) -> Result<List> {
    let service = PageService::new(db.clone(), event_bus.clone());
    let rows = service.list_public_visible_with_locale_fallback(tenant, filter, fallback, channel).await
        .map_err(|err| async_graphql::Error::new(err.to_string()))?; // report
    Ok(rows)
}
async fn published_landing(ctx: &Context<'_>, page: &Page) -> Result<Option<Landing>> {
    let db = ctx.data::<DatabaseConnection>()?;
    PageBuilderArtifactService::new(db.clone()).with_cache(cache(ctx))
        .load_public_bound_artifact_with_fallback(tenant, id, locale, fallback, channel).await
        .map(|artifact| artifact.map(Into::into))
        .map_err(|err| async_graphql::Error::new(err.to_string())) // report
}
"#;
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(i, line)| line.contains("// report").then_some(i + 1))
        .collect();
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), expected);
    assert!(selected("src/graphql/query.rs", source).is_empty());
    for clean in [
        source
            .replace(
                "async_graphql::Error::new(err.to_string())",
                "async_graphql::Error::new(\"unavailable\")",
            )
            .replace(
                "async_graphql::Error::new(error.to_string())",
                "async_graphql::Error::new(\"unavailable\")",
            ),
        source.replace(
            "use crate::{PageService, PageBuilderArtifactService}",
            "use other::{PageService, PageBuilderArtifactService}",
        ),
        source.replace("db.clone()", "unknown.clone()"),
        format!("use unknown::*;\n{source}"),
        format!("mod async_graphql {{}}\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
    let unknown_branch =
        source.replace("get_public_by_slug_with_locale_fallback", "unknown_by_slug");
    assert_eq!(
        selected(path, &unknown_branch),
        expected
            .iter()
            .copied()
            .filter(|n| *n != expected[1])
            .collect::<Vec<_>>()
    );
    let safe_match = source.replace(
        "Err(error) => return Err(async_graphql::Error::new(error.to_string()))",
        "Err(error) => return Err(map_pages_error(error))",
    );
    assert_eq!(selected(path, &safe_match), expected[1..]);
    let alternate_bus = source.replace("event_bus.clone()", "other_bus.clone()");
    assert_eq!(selected(path, &alternate_bus), [expected[5]]);
    let alternate_builder =
        source.replace(".with_cache(cache(ctx))", ".unknown_builder(cache(ctx))");
    assert_eq!(selected(path, &alternate_builder), expected[..5]);
    let shadowed = source.replace(
        "let rows = service.list(tenant",
        "let service = unknown(); let rows = service.list(tenant",
    );
    assert_eq!(
        selected(path, &shadowed),
        expected
            .iter()
            .copied()
            .filter(|n| *n != expected[2])
            .collect::<Vec<_>>()
    );
}

#[test]
fn search_admin_raw_core_error_requires_propagated_database_read() {
    let path = "crates/modules/rustok-search/admin/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
#[path = "native_server_adapter/mapping.rs"]
mod mapping;
#[cfg(feature = "ssr")]
use mapping::*;
#[cfg(feature = "ssr")]
fn map_core_error(error: rustok_core::Error) -> ServerFnError {
    ServerFnError::new(error.to_string())
}
#[server(prefix = "/api/fn", endpoint = "search/bootstrap")]
async fn search_admin_bootstrap_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, TenantContext};
        let diagnostics = rustok_search::SearchDiagnosticsService::snapshot(db, tenant, extensions).await.map_err(map_core_error)?;
        Ok(payload(diagnostics))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [9]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    for clean in [
        source.replace("rustok_core::Error", "rustok_core::OtherError"),
        source.replace("error.to_string()", "\"unavailable\""),
        source.replace("map_core_error)?", "map_core_error)"),
        source.replace("snapshot(db, tenant, extensions)", "snapshot(db, tenant)"),
        source.replace("SearchDiagnosticsService", "OtherService"),
        source.replace(
            "rustok_search::SearchDiagnosticsService",
            "other::SearchDiagnosticsService",
        ),
        source.replace("native_server_adapter/mapping.rs", "other_mapping.rs"),
        source.replace(
            "#[cfg(feature = \"ssr\")]\nuse mapping::*;",
            "use mapping::*;",
        ),
        source.replace("use leptos::prelude::expect_context;", "use other::*;"),
        source.replace(
            "use leptos::prelude::expect_context;",
            "use other::map_core_error;",
        ),
        source.replace(
            "let diagnostics =",
            "let map_core_error = bounded_mapper; let diagnostics =",
        ),
        source
            .replace(
                "let diagnostics = rustok_search",
                "let diagnostics = async { rustok_search",
            )
            .replace(
                "map_err(map_core_error)?;",
                "map_err(map_core_error)? }.await;",
            ),
        source.replace("#[server(prefix", "#[server(input = CustomCodec, prefix"),
        format!("use other as rustok_search;\n{source}"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
    let tail_unknown = source.replace(
        "let diagnostics = rustok_search::SearchDiagnosticsService::snapshot(db, tenant, extensions).await.map_err(map_core_error)?;\n        Ok(payload(diagnostics))",
        "unknown().await.map_err(map_core_error)"
    );
    assert!(selected(path, &tail_unknown).is_empty());
}

#[test]
fn search_storefront_raw_display_requires_qualified_audience_result() {
    let path = "crates/modules/rustok-search/storefront/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}
#[server(prefix = "/api/fn", endpoint = "search/storefront-search")]
async fn storefront() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_search::{SearchQuery, PgSearchEngine};
        let result = rustok_search::execute_audience_eligible_search(db, engine, query, channel, context).await.map_err(server_error)?;
        Ok(payload(result))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [4]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    for clean in [
        source.replace("error.to_string()", "\"unavailable\""),
        source.replace("impl std::fmt::Display", "impl other::Display"),
        source.replace("map_err(server_error)?", "map_err(server_error)"),
        source.replace(
            "db, engine, query, channel, context",
            "db, engine, query, channel",
        ),
        source.replace(
            "rustok_search::execute_audience_eligible_search",
            "other::execute_audience_eligible_search",
        ),
        source.replace(
            "execute_audience_eligible_search",
            "resolve_trusted_storefront_channel",
        ),
        source.replace(
            "use leptos::prelude::expect_context;",
            "use other::server_error;",
        ),
        source.replace(
            "use leptos::prelude::expect_context;",
            "use other as rustok_search;",
        ),
        source.replace("let result =", "let server_error = bounded; let result ="),
        source
            .replace(
                "let result = rustok_search",
                "let result = async { rustok_search",
            )
            .replace("map_err(server_error)?;", "map_err(server_error)? }.await;"),
        source.replace("#[server(prefix", "#[server(output = CustomCodec, prefix"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn search_admin_settings_constructor_requires_direct_dberr_propagation() {
    let path = "crates/modules/rustok-search/admin/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
#[path = "native_server_adapter/mapping.rs"]
mod mapping;
#[cfg(feature = "ssr")]
use mapping::*;
#[server(prefix = "/api/fn", endpoint = "search/bootstrap")]
async fn bootstrap() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::TenantContext;
        let settings = rustok_search::SearchSettingsService::load_effective(db, tenant).await.map_err(ServerFnError::new)?;
        Ok(payload(settings))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [12]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    for clean in [
        source.replace(
            "ServerFnError::new)?",
            "|_| ServerFnError::new(\"unavailable\"))?",
        ),
        source.replace("ServerFnError::new)?", "ServerFnError::new)"),
        source.replace("load_effective(db, tenant)", "load_effective(db)"),
        source.replace("SearchSettingsService", "OtherService"),
        source.replace("load_effective", "other_method"),
        source.replace(
            "rustok_search::SearchSettingsService",
            "other::SearchSettingsService",
        ),
        source.replace(
            "use rustok_api::TenantContext;",
            "use other::ServerFnError;",
        ),
        source.replace(
            "use rustok_api::TenantContext;",
            "use other as rustok_search;",
        ),
        source.replace("native_server_adapter/mapping.rs", "unreviewed.rs"),
        source.replace("#[server(prefix", "#[server(input = CustomCodec, prefix"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn ai_native_display_mapper_requires_reviewed_client_and_management_result() {
    let path = "crates/modules/rustok-ai/admin/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}
#[server(prefix = "/api/fn", endpoint = "ai/session", client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn detail() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let item = rustok_ai::AiManagementService::chat_session_detail(db, tenant, session).await.map_err(server_error)?;
        Ok(payload(item))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [4]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    let second_call = source.replace(
        "Ok(payload(item))",
        "let profile = rustok_ai::AiManagementService::deactivate_provider_profile(db, operator, id).await.map_err(server_error)?; Ok(payload(item, profile))",
    );
    assert_eq!(selected(path, &second_call), [4]);
    let default_client = source.replace(
        ", client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient",
        "",
    );
    assert_eq!(selected(path, &default_client), [4]);
    for clean in [
        source.replace("error.to_string()", "\"unavailable\""),
        source.replace("impl std::fmt::Display", "impl other::Display"),
        source.replace("map_err(server_error)?", "map_err(server_error)"),
        source.replace(
            "chat_session_detail(db, tenant, session)",
            "chat_session_detail(db, tenant)",
        ),
        source.replace("chat_session_detail", "unknown_method"),
        source.replace("AiManagementService", "OtherService"),
        source.replace(
            "rustok_ai::AiManagementService",
            "other::AiManagementService",
        ),
        source.replace("let item =", "let server_error = bounded; let item ="),
        source.replace("let item =", "use other as rustok_ai; let item ="),
        source.replace("let item =", "use other as rustok_auth_ui; let item ="),
        source.replace("AuthorizedBrowserClient", "OtherClient"),
        source.replace("#[server(prefix", "#[server(output = CustomCodec, prefix"),
        source.replace("#[server(prefix", "#[server(client = OtherClient, prefix"),
        source
            .replace("let item = rustok_ai", "let item = async { rustok_ai")
            .replace("map_err(server_error)?;", "map_err(server_error)? }.await;"),
        format!("use other as rustok_ai;\n{source}"),
        format!("use other as rustok_auth_ui;\n{source}"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn region_native_raw_errors_require_direct_typed_service_and_returned_helper() {
    let path = "crates/modules/rustok-region/admin/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
async fn load_region_detail(region_service: &rustok_region::RegionService, tenant: Tenant, id: Id, locale: Locale) -> Result<Payload, ServerFnError> {
    let region = region_service.get_region(tenant, id, locale, fallback).await.map_err(ServerFnError::new)?;
    Ok(payload(region))
}
#[server(prefix = "/api/fn", endpoint = "region/create")]
async fn create() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_region::{RegionService, CreateRegionInput};
        let service = RegionService::new(db);
        let created = service.create_region(tenant, input).await.map_err(ServerFnError::new)?;
        load_region_detail(&service, tenant, created.id, locale).await
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
#[server(prefix = "/api/fn", endpoint = "region/list")]
async fn list() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_region::RegionService;
        let service = RegionService::new(db);
        let items = service.list_regions(tenant, locale, fallback).await.map_err(ServerFnError::new)?.into_iter().map(map_region_list_item).collect();
        Ok(payload(items))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [4, 13, 25]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    for clean in [
        source.replace("rustok_region::", "other::"),
        source.replace(
            "ServerFnError::new)?",
            "|_| ServerFnError::new(\"unavailable\"))?",
        ),
        source.replace("RegionService::new(db)", "OtherService::new(db)"),
        source.replace("let service =", "let mut service ="),
        format!("use other as rustok_region;\n{source}"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
    for (replacement, expected) in [
        (
            source.replace(
                "load_region_detail(&service, tenant, created.id, locale).await",
                "Ok(payload(created))",
            ),
            vec![13, 25],
        ),
        (
            source.replace(
                "region_service: &rustok_region::RegionService",
                "region_service: &other::RegionService",
            ),
            vec![13, 25],
        ),
        (
            source.replace(
                "let region = region_service",
                "let region_service = other; let region = region_service",
            ),
            vec![13, 25],
        ),
        (
            source.replace(
                "let created = service",
                "let service = other; let created = service",
            ),
            vec![25],
        ),
        (
            source.replace("create_region(tenant, input)", "create_region(tenant)"),
            vec![4, 25],
        ),
        (
            source.replace("map(map_region_list_item)", "map(other_projection)"),
            vec![4, 13],
        ),
        (
            source
                .replace("let items = service", "let items = async { service")
                .replace(
                    ".map(map_region_list_item).collect();",
                    ".map(map_region_list_item).collect() }.await;",
                ),
            vec![4, 13],
        ),
        (
            source.replace(
                "endpoint = \"region/create\"",
                "endpoint = \"region/create\", output = CustomCodec",
            ),
            vec![25],
        ),
    ] {
        assert_eq!(selected(path, &replacement), expected, "{replacement}");
    }
}

#[test]
fn brand_native_raw_error_closures_require_owner_port_constructor_and_visible_branch() {
    let path = "crates/modules/rustok-brand/admin/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "brand/detail")]
async fn detail() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_brand::{BrandPort, BrandService};
        let service = BrandService::new(db);
        let brand = service.get_brand(tenant, id, locale).await.map_err(|e| ServerFnError::new(e.to_string()))?;
        Ok(payload(brand))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
#[server(prefix = "/api/fn", endpoint = "brand/command")]
async fn brand_command_native(command: BrandAdminCommand) -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_brand::{BrandPort, BrandService, CreateBrandInput, UpdateBrandInput};
        let service = BrandService::new(db).with_logo_provider(images).with_event_bus(bus, actor);
        match command {
            BrandAdminCommand::Create { draft } => {
                let item = service.create_brand(tenant, draft).await.map_err(|e| ServerFnError::new(e.to_string()))?;
                Ok(payload(item))
            }
            BrandAdminCommand::Update { id, draft } => {
                let item = service.update_brand(tenant, id, draft).await.map_err(|e| ServerFnError::new(e.to_string()))?;
                Ok(payload(item))
            }
            BrandAdminCommand::Delete { id } => {
                service.delete_brand(tenant, id).await.map_err(|e| ServerFnError::new(e.to_string()))?;
                Ok(payload(()))
            }
        }
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [8, 22, 26, 30]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    for clean in [
        source.replace("e.to_string()", "\"unavailable\""),
        source.replace("BrandPort,", "BrandPublicReadPort,"),
        source.replace("rustok_brand::{", "other::{"),
        source.replace("BrandService::new", "OtherService::new"),
        source.replace("let service =", "let mut service ="),
        source.replace(
            "use rustok_brand::{",
            "use other::UnknownTrait; use rustok_brand::{",
        ),
        source.replace(
            "map_err(|e| ServerFnError::new(e.to_string()))?",
            "map_err(|e| ServerFnError::new(e.to_string()))",
        ),
        format!("use other as rustok_brand;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
    for (replacement, expected) in [
        (
            source.replace("get_brand(tenant, id, locale)", "get_brand(tenant, id)"),
            vec![22, 26, 30],
        ),
        (
            source.replace("with_event_bus(bus, actor)", "unknown_builder(bus, actor)"),
            vec![8],
        ),
        (
            source.replace(
                "BrandAdminCommand::Create { draft }",
                "BrandAdminCommand::Create { draft } if allowed",
            ),
            vec![8, 26, 30],
        ),
        (
            source.replace(
                "let item = service.update_brand",
                "let service = other; let item = service.update_brand",
            ),
            vec![8],
        ),
        (
            source.replace(
                "endpoint = \"brand/command\"",
                "endpoint = \"brand/command\", output = CustomCodec",
            ),
            vec![8],
        ),
    ] {
        assert_eq!(selected(path, &replacement), expected, "{replacement}");
    }
}

#[test]
fn pages_public_route_raw_errors_require_reviewed_owner_and_visible_return_boundary() {
    let path = "crates/modules/rustok-pages/storefront/src/transport/host_route_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "pages/route-decision")]
async fn storefront_page_route_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_pages::{PageRouteService, PageService, PageBuilderArtifactService, PagesError};
        use rustok_tenant::TenantService;
        let tenant = if let Some(tenant) = context {
            tenant
        } else {
            let tenant = TenantService::new(db).get_tenant_by_slug(slug).await.map_err(ServerFnError::new)?;
            tenant
        };
        let route_service = PageRouteService::new(db);
        for candidate_locale in locale_candidates {
            let route = match route_service.resolve(tenant, candidate_locale, slug).await {
                Ok(route) => route,
                Err(error) if page_error_code(&error) == Some(PAGE_ROUTE_NOT_FOUND) => continue,
                Err(error) => return Err(ServerFnError::new(error.to_string())),
            };
            let page = match PageService::new(db, bus).get_with_locale_fallback(tenant, security, id, candidate_locale, fallback).await {
                Ok(page) => page,
                Err(PagesError::PageNotFound(_)) | Err(PagesError::Forbidden(_)) => return Ok(not_found()),
                Err(error) => return Err(ServerFnError::new(error.to_string())),
            };
            let landing = PageBuilderArtifactService::new(db).has_public_bound_artifact_with_fallback(tenant, id, candidate_locale, fallback, channel).await.map_err(|error| ServerFnError::new(error.to_string()))?;
            return Ok(payload(route, page, landing));
        }
        Ok(not_found())
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [11, 19, 24, 26]);
    assert!(selected("src/host_route_adapter.rs", source).is_empty());
    for clean in [
        source.replace("use rustok_pages::", "use other::"),
        source.replace("use rustok_tenant::", "use other::"),
        source
            .replace("error.to_string()", "\"unavailable\"")
            .replace(
                "map_err(ServerFnError::new)?",
                "map_err(|_| ServerFnError::new(\"unavailable\"))?",
            ),
        source.replace("#[server(prefix", "#[server(output = CustomCodec, prefix"),
        source
            .replace("let route_service =", "let mut route_service =")
            .replace(
                "map_err(ServerFnError::new)?",
                "map_err(|_| ServerFnError::new(\"unavailable\"))?",
            ),
        format!("use other as rustok_pages;\n{source}"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
    for (replacement, expected) in [
        (source.replace("get_tenant_by_slug(slug)", "get_tenant_by_slug(slug, other)"), vec![19,24,26]),
        (source.replace("resolve(tenant, candidate_locale, slug)", "resolve(tenant, slug)"), vec![11,24,26]),
        (source.replace("PageService::new(db, bus)", "OtherService::new(db, bus)"), vec![11,19,26]),
        (source.replace("has_public_bound_artifact_with_fallback(tenant, id, candidate_locale, fallback, channel)", "has_public_bound_artifact_with_fallback(tenant, id, channel)"), vec![11,19,24]),
        (source.replace("Err(error) => return Err(ServerFnError::new(error.to_string()))", "Err(error) if allowed => return Err(ServerFnError::new(error.to_string()))"), vec![11,26]),
        (source.replace("for candidate_locale in locale_candidates", "for candidate_locale in other_locales"), vec![11]),
        (source.replace("let landing = PageBuilderArtifactService", "let landing = async { PageBuilderArtifactService").replace("map_err(|error| ServerFnError::new(error.to_string()))?;", "map_err(|error| ServerFnError::new(error.to_string()))? }.await;"), vec![11,19,24]),
        (source.replace("let route = match route_service", "let route_service = other; let route = match route_service"), vec![]),
    ] {
        assert_eq!(selected(path, &replacement), expected, "{replacement}");
    }
}

#[test]
fn profiles_storefront_raw_error_requires_reviewed_presentation_chain() {
    let path = "crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs";
    let source = r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "profiles/storefront/profile")]
async fn profiles_storefront_profile_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_profiles::{ProfilePresentationService, ProfileError};
        let profile = match ProfilePresentationService::for_audience(db, audience)
            .with_social_graph_runtime(social)
            .with_taxonomy_runtime(taxonomy)
            .get_profile_by_handle(tenant, handle, locale, fallback).await
        {
            Ok(profile) => profile,
            Err(ProfileError::ProfileByHandleNotFound(_)) => return Ok(not_found()),
            Err(error) => return Err(ServerFnError::new(error.to_string())),
        };
        Ok(payload(profile))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [14]);
    assert!(selected("src/native_server_adapter.rs", source).is_empty());
    for clean in [
        source.replace("error.to_string()", "\"unavailable\""),
        source.replace("use rustok_profiles::", "use other::"),
        source.replace(
            "ProfilePresentationService::for_audience",
            "OtherService::for_audience",
        ),
        source.replace("for_audience(db, audience)", "for_audience(db)"),
        source.replace("with_taxonomy_runtime(taxonomy)", "other_builder(taxonomy)"),
        source.replace(
            "get_profile_by_handle(tenant, handle, locale, fallback)",
            "get_profile_by_handle(tenant, handle)",
        ),
        source.replace("Err(error) =>", "Err(error) if allowed =>"),
        source.replace(
            "return Err(ServerFnError::new(error.to_string()))",
            "Err(ServerFnError::new(error.to_string()))",
        ),
        source
            .replace("let profile = match", "let profile = async { match")
            .replace(
                "};\n        Ok(payload(profile))",
                "} }.await;\n        Ok(payload(profile))",
            ),
        source.replace(
            "let profile = match",
            "let ProfilePresentationService = other; let profile = match",
        ),
        source.replace("let profile = match", "use other::Err; let profile = match"),
        source.replace("#[server(prefix", "#[server(output = CustomCodec, prefix"),
        format!("use other as rustok_profiles;\n{source}"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn profiles_graphql_grouped_database_classification_keeps_raw_message() {
    let query = "crates/modules/rustok-profiles/src/graphql/query.rs";
    let mutation = "crates/modules/rustok-profiles/src/graphql/mutation.rs";
    let source = r#"use async_graphql::{FieldError, Object, Result};
use rustok_api::{graphql::GraphQLError, TenantContext};
use crate::ProfileError;
use super::{MODULE_SLUG, types::*};
fn map_profile_error(error: ProfileError) -> async_graphql::Error {
    let message = error.to_string();
    match error {
        ProfileError::Validation(_) => <FieldError as GraphQLError>::bad_user_input(&message),
        ProfileError::ProfileByHandleNotFound(_) => <FieldError as GraphQLError>::not_found(&message),
        ProfileError::PresentationUnavailable | ProfileError::Database(_) => <FieldError as GraphQLError>::internal_error(&message),
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(query, source), [10]);
    assert_eq!(selected(mutation, source), [10]);
    assert!(selected("src/graphql/query.rs", source).is_empty());
    let single = source.replace("ProfileError::PresentationUnavailable | ", "");
    assert_eq!(selected(query, &single), [10]);
    for clean in [
        source.replace(
            "internal_error(&message)",
            "internal_error(\"unavailable\")",
        ),
        source.replace(
            "let message = error.to_string();",
            "let message = public_message(&error);",
        ),
        source.replace("ProfileError::Database(_)", "ProfileError::Validation(_)"),
        source.replace(
            "ProfileError::Database(_) =>",
            "ProfileError::Database(_) if allowed =>",
        ),
        source.replace("use crate::ProfileError;", "use other::ProfileError;"),
        source.replace("graphql::GraphQLError", "other::GraphQLError"),
        source.replace("use async_graphql::{FieldError", "use other::{FieldError"),
        source.replace("fn map_profile_error", "fn unrelated_mapper"),
        source.replace("match error {", "match other {"),
        source.replace("internal_error(&message)", "internal_error(&other)"),
        source
            .replace(
                "ProfileError::Database(_) => <FieldError",
                "ProfileError::Database(_) => { let message = \"bounded\"; <FieldError",
            )
            .replace("internal_error(&message),", "internal_error(&message) },"),
        source.replace("types::*", "other_types::*"),
        format!("use other::*;\n{source}"),
        format!("use other as async_graphql;\n{source}"),
        format!("mod rustok_api {{}}\n{source}"),
    ] {
        assert!(selected(query, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn pages_navigation_storefront_reads_require_reviewed_owner_and_propagation() {
    let pages_path =
        "crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs";
    let nav_path =
        "crates/modules/rustok-navigation/storefront/src/transport/native_server_adapter.rs";
    let pages = r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "pages/storefront-data")]
async fn storefront_pages_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_pages::{PageService, PageBuilderArtifactService};
        use rustok_tenant::TenantService;
        let tenant = if let Some(tenant) = context {
            tenant
        } else {
            let tenant = TenantService::new(db).get_tenant_by_slug(slug).await.map_err(ServerFnError::new)?;
            tenant
        };
        let service = PageService::new(db, bus);
        let selected_page = service.get_public_by_slug_with_locale_fallback(tenant, security, locale, slug, fallback, channel).await.map_err(ServerFnError::new)?;
        let selected_page = match selected_page {
            Some(page) => {
                let landing = PageBuilderArtifactService::new(db).with_cache(cache).load_public_bound_artifact_with_fallback(tenant, page.id, locale, fallback, channel).await.map_err(ServerFnError::new)?.map(published_landing);
                Some(payload(page, landing))
            }
            None => None,
        };
        let items = service.list_public_visible_with_locale_fallback(tenant, filter, fallback, channel).await.map_err(ServerFnError::new)?;
        Ok(payload(selected_page, items))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let navigation = r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "navigation/active-menu")]
async fn active_menu_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_navigation::{MenuBindingService, NavigationError};
        use rustok_tenant::TenantService;
        let tenant = if let Some(tenant) = context {
            tenant
        } else {
            let tenant = TenantService::new(db).get_tenant_by_slug(slug).await.map_err(ServerFnError::new)?;
            tenant
        };
        match MenuBindingService::new(db).get_active(tenant, security, channel, location, locale).await {
            Ok(menu) => Ok(payload(menu)),
            Err(NavigationError::MenuNotFound(_)) => Ok(not_found()),
            Err(error) => Err(ServerFnError::new(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(pages_path, pages), [11, 15, 18, 23]);
    assert_eq!(selected(nav_path, navigation), [11, 17]);
    assert!(selected("src/native_server_adapter.rs", pages).is_empty());
    assert!(selected(pages_path, navigation).is_empty());
    for clean in [
        pages.replace(
            "map_err(ServerFnError::new)?",
            "map_err(|_| ServerFnError::new(\"unavailable\"))?",
        ),
        pages.replace("use rustok_pages::", "use other::"),
        pages.replace("use rustok_tenant::", "use other::"),
        pages.replace("#[server(prefix", "#[server(output = CustomCodec, prefix"),
        format!("use other as rustok_pages;\n{pages}"),
    ] {
        assert!(selected(pages_path, &clean).is_empty(), "{clean}");
    }
    for (replacement, expected) in [
        (
            pages.replace("with_cache(cache)", "unknown_cache(cache)"),
            vec![11, 15, 23],
        ),
        (
            pages.replace("map(published_landing)", "map(other)"),
            vec![11, 15, 23],
        ),
        (
            pages.replace("let service =", "let mut service ="),
            vec![11],
        ),
        (
            pages.replace(
                "list_public_visible_with_locale_fallback(tenant, filter, fallback, channel)",
                "list_public_visible_with_locale_fallback(tenant, filter)",
            ),
            vec![11, 15, 18],
        ),
        (
            pages.replace("Some(page) =>", "Some(page) if allowed =>"),
            vec![11, 15, 23],
        ),
        (
            pages
                .replace(
                    "let landing = PageBuilderArtifactService",
                    "let landing = async { PageBuilderArtifactService",
                )
                .replace(
                    ".map(published_landing);",
                    ".map(published_landing) }.await;",
                ),
            vec![11, 15, 23],
        ),
    ] {
        assert_eq!(
            selected(pages_path, &replacement),
            expected,
            "{replacement}"
        );
    }
    for (replacement, expected) in [
        (
            navigation.replace(
                "ServerFnError::new(error)",
                "ServerFnError::new(\"unavailable\")",
            ),
            vec![11],
        ),
        (
            navigation.replace("MenuBindingService::new", "OtherService::new"),
            vec![11],
        ),
        (
            navigation.replace("Err(error) =>", "Err(error) if allowed =>"),
            vec![11],
        ),
        (
            navigation
                .replace(
                    "match MenuBindingService",
                    "let discarded = match MenuBindingService",
                )
                .replace(
                    "Err(error) => Err(ServerFnError::new(error)),\n        }",
                    "Err(error) => Err(ServerFnError::new(error)),\n        }; Ok(not_found())",
                ),
            vec![11],
        ),
        (
            navigation.replace("use rustok_navigation::", "use other::"),
            vec![],
        ),
    ] {
        assert_eq!(selected(nav_path, &replacement), expected, "{replacement}");
    }
}

#[test]
fn siem_webhook_diagnostics_report_raw_owner_url_and_request_error_only() {
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    let source = r#"use tracing::{info, warn};
struct SiemWebhookConfig { url: String, batch_size: usize }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
enum SiemConfig { Disabled, Webhook(SiemWebhookConfig) }
struct SecurityAudit { siem: SiemConfig }
impl SiemWebhookExporter {
    async fn send_batch(&self, events: &[AuditEvent]) {
        let mut req = self.client.post(&self.config.url).json(&payload);
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                tracing::debug!(url = %self.config.url, count = events.len(), "sent");
            }
            Ok(resp) => {
                warn!(url = %self.config.url, status = %resp.status(), count = events.len(), "failed");
            }
            Err(e) => {
                warn!(url = %self.config.url, error = %e, count = events.len(), "failed");
            }
        }
    }
}
impl SecurityAudit {
    async fn run(mut self) {
        let exporter = match &self.siem {
            SiemConfig::Webhook(cfg) => {
                tracing::info!(url = %cfg.url, batch_size = cfg.batch_size, "enabled");
                Some(SiemWebhookExporter::new(cfg.clone()))
            }
            SiemConfig::Disabled => None,
        };
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-BOUNDED-OWNER-FACTS")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [11, 14, 17, 26]);
    assert!(selected("src/audit.rs", source).is_empty());
    let url_redacted = source
        .replace("%self.config.url", "true")
        .replace("%cfg.url", "true");
    assert_eq!(selected(path, &url_redacted), [17]);
    assert!(selected(path, &url_redacted.replace("%e,", "%e.without_url(),")).is_empty());
    for clean in [
        source.replace("client: reqwest::Client", "client: other::Client"),
        source.replace("url: String", "url: SafeUrl"),
        source.replace("struct SiemWebhookExporter", "struct OtherExporter"),
        format!("use other as tracing;\n{source}"),
        format!("use other::*;\n{source}"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
    assert_eq!(
        selected(
            path,
            &source.replace("req.send().await", "other.send().await")
        ),
        [26]
    );
    assert_eq!(
        selected(
            path,
            &source.replace(
                "tracing::info!(url = %cfg.url",
                "tracing::info!(url = %cfg.url.len()"
            )
        ),
        [11, 14, 17]
    );
    assert_eq!(
        selected(
            path,
            &source.replace(
                "SiemConfig::Webhook(cfg) => {",
                "SiemConfig::Webhook(cfg) => { let cfg = other;"
            )
        ),
        [11, 14, 17]
    );
    assert!(
        selected(
            path,
            &url_redacted.replace("Err(e) => {", "Err(e) => { let e = other;")
        )
        .is_empty()
    );
}

#[test]
fn siem_batch_allocation_requires_an_upper_admission_bound() {
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    let source = r#"struct AuditEvent { id: u64 }
struct SiemWebhookConfig { url: String, batch_size: usize }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
enum SiemConfig { Disabled, Webhook(SiemWebhookConfig) }
struct SecurityAudit { siem: SiemConfig }
impl SecurityAudit {
    async fn run(mut self) {
        let exporter = match &self.siem {
            SiemConfig::Webhook(cfg) => {
                tracing::info!(url = %cfg.url, batch_size = cfg.batch_size, "enabled");
                Some(SiemWebhookExporter::new(cfg.clone()))
            }
            SiemConfig::Disabled => None,
        };
        let batch_size = match &self.siem {
            SiemConfig::Webhook(cfg) => cfg.batch_size.max(1),
            SiemConfig::Disabled => 1,
        };
        let mut batch: Vec<AuditEvent> = Vec::with_capacity(batch_size);
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-UNBOUNDED-ALLOC-OOM")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [19]);
    assert_eq!(
        selected(path, &source.replace("url = %cfg.url, ", "")),
        [19]
    );
    assert_eq!(selected(path, &source.replace("%cfg.url", "true")), [19]);
    assert_eq!(
        selected(path, &source.replace("url: String", "url: SafeUrl")),
        [19]
    );
    assert!(selected("src/audit.rs", source).is_empty());
    for clean in [
        source.replace("cfg.batch_size.max(1)", "cfg.batch_size.clamp(1, 1024)"),
        source.replace(
            "cfg.batch_size.max(1)",
            "cfg.batch_size.max(1).min(MAX_BATCH_SIZE)",
        ),
        source.replace(
            "let mut batch:",
            "if batch_size > MAX_BATCH_SIZE { return; }\n        let mut batch:",
        ),
        source.replace(
            "let exporter =",
            "validate_batch(&self.siem)?;\n        let exporter =",
        ),
        source.replace("Vec::with_capacity(batch_size)", "Vec::with_capacity(10)"),
        source.replace("Vec<AuditEvent>", "Vec<OtherEvent>"),
        source.replace("batch_size: usize", "batch_size: BoundedBatchSize"),
        source.replace(
            "struct SecurityAudit { siem: SiemConfig }",
            "struct SecurityAudit { siem: OtherConfig }",
        ),
        format!("use other::Vec;\n{source}"),
        source.replace("let mut batch:", "use other::Vec;\n        let mut batch:"),
        source.replace(
            "let exporter =",
            "#[cfg(feature = \"other\")] let exporter =",
        ),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn siem_webhook_redirect_review_requires_owned_json_event_send() {
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    let source = r#"struct AuditEvent { id: u64 }
struct SiemWebhookConfig { url: String, auth_header: Option<String>, extra_headers: std::collections::HashMap<String, String>, timeout_secs: u64 }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
impl SiemWebhookExporter {
    fn new(config: SiemWebhookConfig) -> Self {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(config.timeout_secs)).build().unwrap_or_default();
        Self { client, config }
    }
    async fn send_batch(&self, events: &[AuditEvent]) {
        if events.is_empty() { return; }
        let payload = match serde_json::to_value(events) {
            Ok(v) => v,
            Err(e) => { return; }
        };
        let mut req = self.client.post(&self.config.url).json(&payload);
        if let Some(auth) = &self.config.auth_header {
            req = req.header(reqwest::header::AUTHORIZATION, auth);
        }
        for (k, v) in &self.config.extra_headers {
            req = req.header(k.as_str(), v.as_str());
        }
        match req.send().await { Ok(resp) => {}, Err(e) => {} }
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-RUST-CREDENTIAL-FORM-REDIRECT")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [6]);
    assert_eq!(
        selected(
            path,
            &source.replace(
                ".build()",
                ".redirect(reqwest::redirect::Policy::none()).build()"
            )
        ),
        [6]
    );
    assert_eq!(selected(path, &source.replace(".build().unwrap_or_default()", ".redirect(reqwest::redirect::Policy::none()).redirect(reqwest::redirect::Policy::limited(2)).build().unwrap()")), [6]);
    assert!(selected("src/audit.rs", source).is_empty());
    for clean in [
        source.replace(
            ".build().unwrap_or_default()",
            ".redirect(reqwest::redirect::Policy::none()).build().unwrap()",
        ),
        source.replace(
            ".build().unwrap_or_default()",
            ".redirect(custom_policy()).build().unwrap()",
        ),
        source.replace("req.send().await", "other.send().await"),
        source.replace("let mut req = self.client", "let mut req = other.client"),
        source.replace(".json(&payload)", ".json(&other)"),
        source.replace(
            "serde_json::to_value(events)",
            "serde_json::to_value(other)",
        ),
        source.replace("let mut req =", "let payload = sanitized; let mut req ="),
        source.replace("match req.send()", "req = other; match req.send()"),
        source.replace("client: reqwest::Client", "client: other::Client"),
        source.replace("events: &[AuditEvent]", "events: &[OtherEvent]"),
        format!("use other as reqwest;\n{source}"),
        format!("use other as serde_json;\n{source}"),
        source.replace("let client =", "use other as reqwest; let client ="),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}

#[test]
fn siem_audit_drain_detects_only_the_paired_retained_sender() {
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    let source = r#"use tokio::sync::mpsc;
struct AuditEvent { id: u64 }
struct SiemWebhookConfig { url: String, batch_size: usize }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
enum SiemConfig { Disabled, Webhook(SiemWebhookConfig) }
struct AuditLogger { sender: mpsc::Sender<AuditEvent>, enabled: bool }
impl AuditLogger {
    fn new(enabled: bool) -> (Self, mpsc::Receiver<AuditEvent>) {
        let (sender, receiver) = mpsc::channel(1000);
        (Self { sender, enabled }, receiver)
    }
}
struct SecurityAudit { logger: AuditLogger, receiver: mpsc::Receiver<AuditEvent>, siem: SiemConfig }
impl SecurityAudit {
    fn with_siem(enabled: bool, siem: SiemConfig) -> Self {
        let (logger, receiver) = AuditLogger::new(enabled);
        Self { logger, receiver, siem }
    }
    async fn run(mut self) {
        let exporter = match &self.siem {
            SiemConfig::Webhook(cfg) => Some(SiemWebhookExporter::new(cfg.clone())),
            SiemConfig::Disabled => None,
        };
        let mut batch = Vec::new();
        while let Some(event) = self.receiver.recv().await {
            tracing::info!("event");
            batch.push(event);
        }
        if let Some(ref exp) = exporter && !batch.is_empty() {
            exp.send_batch(&batch).await;
        }
    }
}
"#;
    let selected = |path: &str, source: &str| {
        rustok_doctor::scan_source(Path::new(path), source)
            .into_iter()
            .filter(|f| f.pattern_id == "P-SIEM-AUDIT-RETAINED-SENDER")
            .map(|f| f.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(path, source), [25]);
    assert!(selected("src/audit.rs", source).is_empty());
    for clean in [
        source.replace("let mut batch =", "drop(self.logger); let mut batch ="),
        source.replace("let mut batch =", "self.receiver.close(); let mut batch ="),
        source.replace("let mut batch =", "self.release_logger(); let mut batch ="),
        source.replace(
            "batch.push(event);",
            "batch.push(event); if finished() { break; }",
        ),
        source.replace(
            "batch.push(event);",
            "tokio::select! { _ = shutdown => break, }",
        ),
        source.replace(
            "batch.push(event);",
            "self.receiver.close(); batch.push(event);",
        ),
        source.replace("mpsc::Sender<AuditEvent>", "other::Sender<AuditEvent>"),
        source.replace("mpsc::Receiver<AuditEvent>", "other::Receiver<AuditEvent>"),
        source.replace("AuditLogger::new(enabled)", "other::new(enabled)"),
        source.replace("mpsc::channel(1000)", "other::channel(1000)"),
        source.replace(
            "while let Some(event) = self.receiver.recv().await",
            "while let Some(event) = other.recv().await",
        ),
        source.replace("exp.send_batch(&batch).await;", "drop(batch);"),
        source.replace("use tokio::sync::mpsc;", "use other::mpsc;"),
        format!("use other as tracing;\n{source}"),
        source.replace("async fn run(mut self)", "async fn run(&mut self)"),
    ] {
        assert!(selected(path, &clean).is_empty(), "{clean}");
    }
}
