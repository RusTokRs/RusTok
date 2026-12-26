use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

fn command(root: &Path, executable: &str, args: &[&str]) -> Output {
    Command::new(executable)
        .current_dir(root)
        .args(args)
        .env(
            "GIT_CEILING_DIRECTORIES",
            root.parent().expect("test directory has a parent"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .expect("command executes")
}

fn git(root: &Path, args: &[&str]) {
    let output = command(root, "git", args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn doctor(root: &Path, args: &[&str]) -> Output {
    command(root, env!("CARGO_BIN_EXE_rustok-doctor"), args)
}

fn compiler_message(code: &str, path: &Path, line: usize, column: usize, text: &str) -> Value {
    serde_json::json!({
        "reason": "compiler-message",
        "message": {
            "code": {"code": code},
            "level": "warning",
            "spans": [{
                "file_name": path,
                "line_start": line,
                "line_end": line,
                "column_start": column,
                "is_primary": true,
                "text": [{"text": text}]
            }]
        }
    })
}

fn write_cargo_capture(path: &Path, messages: &[Value], success: Option<bool>) {
    let mut lines: Vec<_> = messages.iter().map(Value::to_string).collect();
    if let Some(success) = success {
        lines.push(serde_json::json!({"reason":"build-finished", "success":success}).to_string());
    }
    fs::write(path, lines.join("\n")).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn stdout_failures_return_operational_error_in_every_output_mode() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), "include!(\"local.rs\");\n").unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let cases: &[(&Path, &[&str])] = &[
        (root, &["--help"]),
        (root, &["hygiene", "--path", "source.rs"]),
        (root, &["hygiene", "--path", "source.rs", "--json"]),
        (
            root,
            &["hygiene", "--path", "source.rs", "--github-annotations"],
        ),
        (root, &["hotspots", "--path", "source.rs"]),
        (root, &["hotspots", "--path", "source.rs", "--json"]),
        (&repo, &["coverage"]),
        (&repo, &["coverage", "--json"]),
        (&repo, &["coverage", "--help"]),
    ];
    for (cwd, args) in cases {
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_rustok-doctor"))
            .current_dir(cwd)
            .args(*args)
            .stdout(full)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot write stdout"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn stderr_failure_does_not_panic_while_reporting_an_error() {
    let dir = TempDir::new().unwrap();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustok-doctor"))
        .current_dir(dir.path())
        .arg("--invalid-option")
        .stderr(full)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn coverage_catalog_admission_is_bounded_for_both_projections() {
    const LIMIT: usize = 8 * 1024 * 1024;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let catalog_path = "docs/standards/logic-hygiene-patterns.md";
    let mut source = fs::read(root.join(catalog_path)).unwrap();
    assert!(source.len() < LIMIT);
    source.push(b'\n');
    source.resize(LIMIT, b' ');

    let checkout = TempDir::new().unwrap();
    let catalog = checkout.path().join(catalog_path);
    fs::create_dir_all(catalog.parent().unwrap()).unwrap();
    fs::write(&catalog, source).unwrap();
    for args in [
        &["coverage", "--json"][..],
        &["coverage", "--security", "--json"][..],
    ] {
        let output = doctor(checkout.path(), args);
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(!report["patterns"].as_object().unwrap().is_empty());
    }

    fs::OpenOptions::new()
        .write(true)
        .open(&catalog)
        .unwrap()
        .set_len(LIMIT as u64 + 1)
        .unwrap();
    for args in [
        &["coverage", "--json"][..],
        &["coverage", "--security", "--json"][..],
    ] {
        let output = doctor(checkout.path(), args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("8388608 byte limit"));
    }

    fs::write(&catalog, [0xff]).unwrap();
    for args in [
        &["coverage", "--json"][..],
        &["coverage", "--security", "--json"][..],
    ] {
        let output = doctor(checkout.path(), args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
}

#[test]
fn coverage_rejects_catalog_inventory_over_limit_in_both_projections() {
    use std::fmt::Write;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let catalog = root.join("docs/standards/logic-hygiene-patterns.md");
    fs::create_dir_all(catalog.parent().unwrap()).unwrap();
    let mut markdown = String::new();
    for index in 0..=100_000 {
        writeln!(markdown, "### P-FIXTURE-{index:06}").unwrap();
    }
    assert!(markdown.len() < 8 * 1024 * 1024);
    fs::write(catalog, markdown).unwrap();
    for args in [
        &["coverage", "--json"][..],
        &["coverage", "--security", "--json"][..],
    ] {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("100000 distinct pattern ID limit"));
    }
}

#[test]
fn coverage_reports_the_repository_catalog_and_detects_missing_documentation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let output = doctor(&root, &["coverage", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["patterns"]["P-MAP-ERR-STRING-CONVERSION-MISMATCH"],
        "compiler"
    );
    assert_eq!(report["patterns"]["P-LINT-SUPPRESSION"], "source");
    assert_eq!(report["patterns"]["P-RUST-LOSSY-NUMERIC-CAST"], "compiler");
    assert_eq!(
        report["patterns"]["P-RUST-EAGER-FALLBACK-ALLOCATION"],
        "compiler"
    );
    assert_eq!(
        report["patterns"]["P-RUST-STRING-FORMAT-ALLOCATION"],
        "compiler"
    );
    for rule in [
        "P-RUST-UNBOUNDED-CHANNEL",
        "P-RUST-POISON-RECOVERY",
        "P-RUST-ASYNC-BUSY-WAIT",
        "P-RUST-RETRY-WITHOUT-BOUND",
        "P-RUST-RUNTIME-CREATION-IN-LOOP",
        "P-RUST-THREAD-SPAWN-IN-LOOP",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-DROP-BLOCKING",
        "P-RUST-DROP-PANIC",
        "P-RUST-BLOCKING-TASK-CANCELLATION",
        "P-RUST-IO-ERROR-DISCARDED",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-CLONE-BEFORE-FILTER",
        "P-RUST-REPEATED-SORT",
        "P-RUST-SORT-FOR-EXTREMUM",
        "P-RUST-COUNT-FOR-EXISTENCE",
        "P-RUST-CHAR-COUNT-FOR-LIMIT",
        "P-RUST-REDUNDANT-WHITESPACE-ADAPTER",
        "P-RUST-JSON-CLONE-FOR-STATUS",
        "P-RUST-JSON-ROUND-TRIP",
        "P-RUST-STRING-REBUILD-IN-LOOP",
        "P-RUST-REPEATED-LINEAR-LOOKUP",
        "P-RUST-REPEATED-FILTER-NORMALIZATION",
        "P-RUST-LITERAL-REPLACE-CHAIN",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-REDUNDANT-ZERO-FILL",
        "P-RUST-DISCARDED-RAW-OWNER",
        "P-RUST-FORGOTTEN-FRESH-OWNER",
        "P-RUST-REDUNDANT-MANUALLYDROP",
        "P-RUST-RAW-OWNER-ROUND-TRIP",
        "P-RUST-REDUNDANT-UNSAFE-BLOCK",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    assert_eq!(
        report["patterns"]["P-RUST-RAW-POINTER-ALIASING"],
        "owner_review"
    );
    assert_eq!(
        report["patterns"]["P-RUST-UNBOUNDED-RAW-LIFETIME"],
        "owner_review"
    );
    for rule in [
        "P-RUST-NAN-COMPARISON",
        "P-RUST-INTEGER-DIVISION-BEFORE-FLOAT",
        "P-RUST-LITERAL-OVERFLOW-POLICY",
        "P-RUST-UNCHECKED-ALLOCATION-SIZE",
        "P-RUST-REVERSED-LITERAL-RANGE",
        "P-RUST-DURATION-UNIT-MISMATCH",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-REGEX-COMPILE-IN-LOOP",
        "P-RUST-FLUSH-IN-LOOP",
        "P-RUST-UNBUFFERED-FILE-BYTES",
        "P-RUST-INTERVAL-RECREATED-IN-LOOP",
        "P-RUST-HTTP-FULL-BODY-BUFFER",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-CONSTANT-ASYNC-FUNCTION",
        "P-RUST-IMMEDIATE-CONSTANT-ASYNC",
        "P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT",
        "P-RUST-IDENTICAL-CONSTANT-BRANCHES",
        "P-RUST-IGNORED-ARGUMENT-SUCCESS",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-SEQUENTIAL-HTTP-GET",
        "P-RUST-REPEATED-FILE-READ",
        "P-RUST-FILE-SYNC-IN-LOOP",
        "P-RUST-FULL-STREAM-BUFFER",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-SLICE-MEMBERSHIP-IN-LOOP",
        "P-RUST-LINEAR-MEMBERSHIP-FILTER",
        "P-RUST-CLONE-BEFORE-SEARCH",
        "P-RUST-ALLOCATING-SORT-KEY",
        "P-RUST-LINEAR-DEDUP-LOOP",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-CONSTANT-VALIDATION",
        "P-RUST-EMPTY-LOOKUP-CONTRACT",
        "P-RUST-PASSTHROUGH-FUNCTION",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    assert_eq!(
        report["patterns"]["P-RUST-ERROR-CAUSE-DISCARDED"],
        "compiler"
    );
    assert_eq!(report["patterns"]["P-RUST-LOCK-CONTENTION"], "owner_review");
    assert_eq!(report["patterns"]["P-RUST-LOCK-FOR-ATOMIC"], "compiler");
    for rule in [
        "P-RUST-LARGE-STACK-ALLOCATION",
        "P-RUST-OVERALIGNMENT",
        "P-RUST-OWNED-ARGUMENT-NOT-CONSUMED",
        "P-RUST-REFERENCE-COUNTING-OVERUSE",
        "P-RUST-UNNECESSARY-NESTED-INDIRECTION",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-SMALLVEC-OVERUSE",
        "P-RUST-REUSE-HOT-ALLOCATIONS",
        "P-RUST-UNPLANNED-COLLECTION-GROWTH",
        "P-RUST-BLOCK-ON-IN-ASYNC",
        "P-RUST-UNNECESSARY-TASK-SPAWN",
        "P-RUST-UNBOUNDED-TASK-FANOUT",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    for rule in [
        "P-RUST-ASYNC-MUTEX-OVERUSE",
        "P-RUST-BOOLEAN-PARAMETER-TRAP",
        "P-RUST-STRINGLY-TYPED-API",
        "P-RUST-ERROR-TYPE-ERASURE",
        "P-RUST-ALLOCATING-TELEMETRY-HOTPATH",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    assert_eq!(
        report["patterns"]["P-RUST-DEFAULT-INVALID-STATE"],
        "owner_review"
    );
    for rule in [
        "P-RUST-OVERGENERALIZED-GENERICS",
        "P-RUST-REDUNDANT-COW",
        "P-RUST-REDUNDANT-REFCELL",
        "P-RUST-REDUNDANT-PIN",
        "P-RUST-IDENTITY-CONVERSION",
    ] {
        assert_eq!(report["patterns"][rule], "source", "{rule}");
    }
    assert_eq!(report["patterns"]["P-RUST-DEREF-ABUSE"], "owner_review");
    assert_eq!(
        report["patterns"]["P-RUST-DYNAMIC-DISPATCH-HOTPATH"],
        "owner_review"
    );
    assert_eq!(report["patterns"]["P-RUST-FALSE-SHARING"], "owner_review");
    assert_eq!(
        report["patterns"]["P-RUST-STRUCT-LAYOUT-PADDING"],
        "owner_review"
    );
    let total: u64 = ["source_rules", "compiler_rules", "owner_review"]
        .iter()
        .map(|&field| report[field].as_u64().unwrap())
        .sum();
    assert_eq!(
        total as usize,
        report["patterns"].as_object().unwrap().len()
    );

    let checkout = TempDir::new().unwrap();
    let docs = checkout.path().join("docs/standards");
    fs::create_dir_all(&docs).unwrap();
    fs::write(docs.join("logic-hygiene-patterns.md"), "# Empty catalog").unwrap();
    let output = doctor(checkout.path(), &["coverage", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Missing from docs/standards/logic-hygiene-patterns.md"));
    assert!(stderr.contains("P-LINT-SUPPRESSION"));

    let mut headings = report["patterns"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|id| id.as_str() != "P-LINT-SUPPRESSION")
        .map(|id| format!("### {id}\n"))
        .collect::<String>();
    headings.push_str("See P-LINT-SUPPRESSION for details.\n");
    let catalog = docs.join("logic-hygiene-patterns.md");
    fs::write(&catalog, &headings).unwrap();
    let output = doctor(checkout.path(), &["coverage", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("P-LINT-SUPPRESSION"));
    headings.push_str(concat!(
        "````markdown\n",
        "### P-LINT-SUPPRESSION\n",
        "```\n",
        "| `P-LINT-SUPPRESSION` | Example only |\n",
        "````\n",
    ));
    fs::write(&catalog, &headings).unwrap();
    for args in [
        &["coverage", "--json"][..],
        &["coverage", "--security", "--json"][..],
    ] {
        let output = doctor(checkout.path(), args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("P-LINT-SUPPRESSION"));
    }

    headings.push_str("\n| `P-LINT-SUPPRESSION` | Orphan row |\n");
    fs::write(&catalog, &headings).unwrap();
    let output = doctor(checkout.path(), &["coverage", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");

    headings.push_str(concat!(
        "\n| Pattern | Description |\n",
        "| --- | --- |\n",
        "| `P-LINT-SUPPRESSION` | Documented rule |\n"
    ));
    fs::write(catalog, headings).unwrap();
    assert!(
        doctor(checkout.path(), &["coverage", "--json"])
            .status
            .success()
    );
}

#[test]
fn workspace_scan_includes_operational_tools() {
    let dir = TempDir::new().unwrap();
    let tools = dir.path().join("ops");
    fs::create_dir(&tools).unwrap();
    fs::write(
        tools.join("operation.rs"),
        "#![allow(clippy::print_stdout)]",
    )
    .unwrap();
    let output = doctor(dir.path(), &["hygiene", "--all", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], "P-LINT-SUPPRESSION");
    assert_eq!(report["findings"][0]["file"], "ops/operation.rs");
}

#[test]
fn eager_fallback_is_imported_from_clippy_without_a_native_duplicate() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("probe.rs");
    let source = include_str!("fixtures/clippy_overlap.rs");
    fs::write(root.join(file), source).unwrap();
    let own = doctor(root, &["hygiene", "--path", "probe.rs", "--json"]);
    assert!(own.status.success(), "{own:?}");
    let native: Value = serde_json::from_slice(&own.stdout).unwrap();
    assert_eq!(native["ast_parse_failures"], json!([]));
    let native = native["findings"].as_array().unwrap();
    for (id, count) in [
        ("P-RUST-EAGER-FALLBACK-ALLOCATION", 0),
        ("P-RUST-CHAR-COUNT-FOR-LIMIT", 1),
        ("P-RUST-INTERMEDIATE-COLLECT", 1),
        ("P-RUST-REDUNDANT-WHITESPACE-ADAPTER", 2),
    ] {
        assert_eq!(
            native
                .iter()
                .filter(|finding| finding["pattern_id"] == id)
                .count(),
            count,
            "{id}",
        );
    }

    let markers = [
        "// path_clone",
        "// json_fallback",
        "// format_fallback",
        "// capacity_fallback",
        "// string_capacity_fallback",
    ];
    let messages: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| markers.iter().any(|marker| line.ends_with(marker)))
        .map(|(index, line)| compiler_message("clippy::or_fun_call", file, index + 1, 1, line))
        .collect();
    assert_eq!(messages.len(), markers.len());
    write_cargo_capture(&root.join("cargo.jsonl"), &messages, Some(true));

    let imported = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--rule",
            "P-RUST-EAGER-FALLBACK-ALLOCATION",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert!(imported.status.success(), "{imported:?}");
    let report: Value = serde_json::from_slice(&imported.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), messages.len());
    for finding in findings {
        assert_eq!(finding["pattern_id"], "P-RUST-EAGER-FALLBACK-ALLOCATION");
        assert_eq!(finding["confidence"], "heuristic");
        assert_eq!(finding["evidence"]["kind"], "clippy");
        assert_eq!(finding["evidence"]["code"], "clippy::or_fun_call");
    }
}

#[test]
fn format_append_is_imported_from_clippy_without_a_native_duplicate() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("probe.rs");
    let source = include_str!("fixtures/clippy_format_append.rs");
    let rule = "P-RUST-STRING-FORMAT-ALLOCATION";
    let code = "clippy::format_push_string";
    fs::write(root.join(file), source).unwrap();
    let native = doctor(root, &["hygiene", "--path", "probe.rs", "--json"]);
    assert!(native.status.success(), "{native:?}");
    let report: Value = serde_json::from_slice(&native.stdout).unwrap();
    assert_eq!(report["ast_parse_failures"], json!([]));
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["pattern_id"] != rule)
    );
    let no_capture = doctor(
        root,
        &["hygiene", "--path", "probe.rs", "--rule", rule, "--json"],
    );
    assert_eq!(no_capture.status.code(), Some(2), "{no_capture:?}");
    assert!(
        String::from_utf8_lossy(&no_capture.stderr)
            .contains("compiler rules require --cargo-diagnostics FILE")
    );
    let messages: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("// import"))
        .map(|(index, line)| compiler_message(code, file, index + 1, 1, line))
        .collect();
    assert_eq!(messages.len(), 7);
    let mut duplicated = messages.clone();
    duplicated.extend(messages.clone());
    write_cargo_capture(&root.join("cargo.jsonl"), &duplicated, Some(true));
    let imported = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--rule",
            rule,
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert!(imported.status.success(), "{imported:?}");
    let report: Value = serde_json::from_slice(&imported.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), messages.len());
    for finding in findings {
        assert_eq!(finding["pattern_id"], rule);
        assert_eq!(finding["confidence"], "heuristic");
        assert_eq!(finding["evidence"]["kind"], "clippy");
        assert_eq!(finding["evidence"]["code"], code);
    }
}

#[test]
fn scalar_mutex_diagnostics_are_imported_without_type_only_warning() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("probe.rs");
    let source = include_str!("fixtures/clippy_scalar_mutex.rs");
    let rule = "P-RUST-LOCK-FOR-ATOMIC";
    fs::write(root.join(file), source).unwrap();
    let native = doctor(root, &["hygiene", "--path", "probe.rs", "--json"]);
    assert!(native.status.success(), "{native:?}");
    let native: Value = serde_json::from_slice(&native.stdout).unwrap();
    assert_eq!(native["ast_parse_failures"], json!([]));
    assert!(
        native["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["pattern_id"] != rule)
    );
    let no_capture = doctor(
        root,
        &["hygiene", "--path", "probe.rs", "--rule", rule, "--json"],
    );
    assert_eq!(no_capture.status.code(), Some(2), "{no_capture:?}");
    assert!(
        String::from_utf8_lossy(&no_capture.stderr)
            .contains("compiler rules require --cargo-diagnostics FILE")
    );
    let messages: Vec<_> = source
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let (_, code) = line.split_once("// import: ")?;
            Some(compiler_message(
                &format!("clippy::{code}"),
                file,
                index + 1,
                1,
                line,
            ))
        })
        .collect();
    assert_eq!(messages.len(), 3);
    let mut duplicated = messages.clone();
    duplicated.extend(messages.clone());
    write_cargo_capture(&root.join("cargo.jsonl"), &duplicated, Some(true));
    let imported = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--rule",
            rule,
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert!(imported.status.success(), "{imported:?}");
    let report: Value = serde_json::from_slice(&imported.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 3);
    for (finding, code) in findings.iter().zip([
        "clippy::mutex_atomic",
        "clippy::mutex_atomic",
        "clippy::mutex_integer",
    ]) {
        assert_eq!(finding["pattern_id"], rule);
        assert_eq!(finding["confidence"], "heuristic");
        assert_eq!(finding["evidence"]["kind"], "clippy");
        assert_eq!(finding["evidence"]["code"], code);
    }
    let strict = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--strict",
            "--json",
        ],
    );
    assert!(strict.status.success(), "{strict:?}");
    let strict: Value = serde_json::from_slice(&strict.stdout).unwrap();
    let strict_imports: Vec<_> = strict["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["pattern_id"] == rule)
        .collect();
    assert_eq!(strict_imports.len(), 3);
}

#[test]
fn ignored_error_cause_is_imported_without_a_native_duplicate() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("probe.rs");
    let source = include_str!("fixtures/clippy_error_cause.rs");
    let rule = "P-RUST-ERROR-CAUSE-DISCARDED";
    let code = "clippy::map_err_ignore";
    fs::write(root.join(file), source).unwrap();
    let native = doctor(root, &["hygiene", "--path", "probe.rs", "--json"]);
    assert!(native.status.success(), "{native:?}");
    let native: Value = serde_json::from_slice(&native.stdout).unwrap();
    assert!(
        native["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["pattern_id"] != rule)
    );

    let messages: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("// import"))
        .map(|(index, line)| compiler_message(code, file, index + 1, 1, line))
        .collect();
    assert_eq!(messages.len(), 3);
    let mut duplicates = messages.clone();
    duplicates.extend(messages.iter().cloned());
    write_cargo_capture(&root.join("cargo.jsonl"), &duplicates, Some(true));

    let imported = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--rule",
            rule,
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert!(imported.status.success(), "{imported:?}");
    let imported: Value = serde_json::from_slice(&imported.stdout).unwrap();
    let findings = imported["findings"].as_array().unwrap();
    assert_eq!(findings.len(), messages.len());
    for finding in findings {
        assert_eq!(finding["pattern_id"], rule);
        assert_eq!(finding["confidence"], "heuristic");
        assert_eq!(finding["evidence"]["kind"], "clippy");
        assert_eq!(finding["evidence"]["code"], code);
        let line = finding["line"].as_u64().unwrap() as usize;
        assert!(source.lines().nth(line - 1).unwrap().ends_with("// import"));
    }
}

#[test]
fn string_map_err_reports_only_compiler_confirmed_mismatches() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("probe.rs");
    let source = r#"enum Error { Validation(String), Number(u32) }
fn valid(r: Result<(), String>) { let _result = r.map_err(Error::Validation); }
fn bad(r: Result<(), u8>) { let _result = r.map_err(Error::Validation); }
fn unrelated(r: Option<u8>) { let _result = r.map(Error::Validation); }
fn different(r: Result<(), u8>) { let _result = r.map_err(Error::Number); }
fn incomplete(r: Result<(), u8>) { let _result = r.map_err(Error::Validation); }
"#;
    let id = "P-MAP-ERR-STRING-CONVERSION-MISMATCH";
    fs::write(root.join(file), source).unwrap();
    let scan = doctor(root, &["hygiene", "--path", "probe.rs", "--json"]);
    assert!(scan.status.success(), "{scan:?}");
    let scan: Value = serde_json::from_slice(&scan.stdout).unwrap();
    assert!(
        scan["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["pattern_id"] != id)
    );
    let diagnostics = [
        (3, "Result::<T, E>::map_err", "String"),
        (4, "Option::<T>::map", "String"),
        (5, "Result::<T, E>::map_err", "u32"),
        (6, "", "String"),
    ].map(|(line, callee, parameter)| {
        let snippet = source.lines().nth(line - 1).unwrap();
        let mut diagnostic = compiler_message("E0631", file, line, 1, snippet);
        diagnostic["message"]["level"] = json!("error");
        diagnostic["message"]["children"] = json!([
            {"message": format!(
                "expected function signature `fn(u8) -> _`\n   found function signature `fn({parameter}) -> _`"
            )},
            {"message": format!("required by a bound in `{callee}`")},
        ]);
        diagnostic
    });
    write_cargo_capture(&root.join("cargo.jsonl"), &diagnostics, Some(false));

    let imported = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--rule",
            id,
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert_eq!(imported.status.code(), Some(2), "{imported:?}");
    let imported: Value = serde_json::from_slice(&imported.stdout).unwrap();
    assert_eq!(imported["cargo_diagnostics"]["build_succeeded"], false);
    let Some([finding]) = imported["findings"].as_array().map(Vec::as_slice) else {
        panic!("unexpected findings: {}", imported["findings"]);
    };
    assert_eq!(finding["pattern_id"], id);
    assert_eq!(finding["line"], 3);
    assert_eq!(finding["evidence"]["kind"], "rustc");
    assert_eq!(finding["evidence"]["code"], "E0631");
    assert_eq!(finding["confidence"], "high");
}

#[test]
fn numeric_cast_diagnostics_preserve_distinct_causes_and_deduplicate_replays() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("record.rs");
    let line = "fn cast(value: i32) -> u8 { value as u8 }";
    fs::write(root.join(file), line).unwrap();
    let codes = [
        "clippy::cast_possible_truncation",
        "clippy::cast_possible_wrap",
        "clippy::cast_precision_loss",
        "clippy::cast_sign_loss",
    ];
    let messages: Vec<_> = codes
        .iter()
        .chain(codes.first())
        .map(|code| compiler_message(code, file, 1, 28, line))
        .collect();
    write_cargo_capture(&root.join("cargo.jsonl"), &messages, Some(true));
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "record.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
            "--strict",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), codes.len());
    for (finding, code) in findings.iter().zip(codes) {
        assert_eq!(finding["pattern_id"], "P-RUST-LOSSY-NUMERIC-CAST");
        assert_eq!(finding["confidence"], "heuristic");
        assert_eq!(finding["evidence"]["code"], code);
    }
}

#[test]
fn cargo_diagnostics_normalize_aliases_and_preserve_parallel_report_order() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let line = "pub fn check() {}";
    fs::create_dir(root.join("nested")).unwrap();
    for number in 0..24 {
        fs::write(root.join(format!("file-{number:02}.rs")), line).unwrap();
    }

    let mut messages = Vec::new();
    for number in 0..24 {
        let name = format!("file-{number:02}.rs");
        let alias = root.join("nested").join("..").join(&name);
        messages.push(compiler_message("static_mut_refs", &alias, 1, 1, line));
        messages.push(compiler_message(
            "let_underscore_lock",
            Path::new(&name),
            1,
            1,
            line,
        ));
        messages.push(compiler_message("let_underscore_lock", &alias, 1, 1, line));
    }
    let capture = root.join("cargo.jsonl");
    let run = |threads| {
        doctor(
            root,
            &[
                "hygiene",
                "--path",
                ".",
                "--cargo-diagnostics",
                "cargo.jsonl",
                "--threads",
                threads,
                "--strict",
                "--json",
            ],
        )
    };
    write_cargo_capture(&capture, &messages, Some(true));
    let serial = run("1");
    messages.reverse();
    write_cargo_capture(&capture, &messages, Some(true));
    let parallel = run("4");
    assert_eq!(serial.status.code(), Some(1), "{serial:?}");
    assert_eq!(parallel.status.code(), Some(1), "{parallel:?}");
    assert_eq!(serial.stdout, parallel.stdout);
    let report: Value = serde_json::from_slice(&serial.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(report["scanned_files"], 24);
    assert_eq!(findings.len(), 48);
    for (number, pair) in findings.as_chunks::<2>().0.iter().enumerate() {
        let name = format!("file-{number:02}.rs");
        assert_eq!(pair[0]["file"], name);
        assert_eq!(pair[1]["file"], name);
        assert_eq!(pair[0]["evidence"]["code"], "let_underscore_lock");
        assert_eq!(pair[1]["evidence"]["code"], "static_mut_refs");
    }

    let stale = compiler_message(
        "static_mut_refs",
        Path::new("nested/../file-00.rs"),
        1,
        1,
        "stale source",
    );
    write_cargo_capture(&capture, &[stale], Some(true));
    let output = run("4");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("diagnostic span does not match"));
    assert!(output.stdout.is_empty());
}

#[test]
fn cargo_diagnostics_join_selected_sources_and_existing_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let selected = Path::new("selected.rs");
    let line = "pub fn check() {}";
    // CRLF working-tree source and the normalized text in Cargo spans.
    fs::write(root.join(selected), format!("{line}\r\n")).unwrap();
    fs::write(root.join("other.rs"), line).unwrap();
    let mappings = [
        (
            "let_underscore_lock",
            "P-RUST-LET-UNDERSCORE-LOCK",
            "rustc",
            "high",
        ),
        (
            "clippy::let_underscore_future",
            "P-RUST-LET-UNDERSCORE-FUTURE",
            "clippy",
            "high",
        ),
        (
            "clippy::unused_io_amount",
            "P-RUST-UNUSED-IO-AMOUNT",
            "clippy",
            "high",
        ),
        (
            "static_mut_refs",
            "P-RUST-STATIC-MUT-REFERENCE",
            "rustc",
            "high",
        ),
        (
            "clippy::await_holding_refcell_ref",
            "P-RUST-AWAIT-HOLDING-REFCELL",
            "clippy",
            "heuristic",
        ),
        (
            "clippy::arc_with_non_send_sync",
            "P-RUST-ARC-NONSEND-SYNC",
            "clippy",
            "heuristic",
        ),
    ];
    let mut messages = vec![serde_json::json!({"reason":"compiler-artifact", "fresh":true})];
    messages.extend(
        mappings
            .iter()
            .map(|(code, ..)| compiler_message(code, selected, 1, 1, line)),
    );
    // Cargo can replay diagnostics for multiple compilation targets.
    messages.push(compiler_message(
        mappings[0].0,
        &root.join(selected),
        1,
        1,
        line,
    ));
    messages.push(compiler_message(
        mappings[0].0,
        Path::new("other.rs"),
        1,
        1,
        line,
    ));
    messages.push(compiler_message("clippy::unmapped", selected, 1, 1, line));
    let mut secondary = compiler_message(mappings[0].0, selected, 200, 1, line);
    secondary["message"]["spans"][0]["is_primary"] = Value::Bool(false);
    messages.push(secondary);
    write_cargo_capture(&root.join("cargo.jsonl"), &messages, Some(true));

    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "selected.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--fail-on",
            "P0",
            "--json",
            "--csv",
            "out.csv",
            "--markdown-report",
            "out.md",
            "--patch",
            "out.patch",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["cargo_diagnostics"]["build_succeeded"], true);
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), mappings.len());
    let mut csv = csv::Reader::from_path(root.join("out.csv")).unwrap();
    let column = csv
        .headers()
        .unwrap()
        .iter()
        .position(|name| name == "column")
        .unwrap();
    let records: Vec<_> = csv.records().map(Result::unwrap).collect();
    assert_eq!(records.len(), findings.len());
    assert!(records.iter().all(|record| record.get(column) == Some("1")));
    let markdown = fs::read_to_string(root.join("out.md")).unwrap();
    assert!(markdown.contains("| Line | Column | Confidence |"));
    assert!(markdown.contains("| `selected.rs:1` | 1 | 1 |"));
    let annotations = doctor(
        root,
        &[
            "--path",
            "selected.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--github-annotations",
        ],
    );
    assert!(annotations.status.success());
    assert!(
        String::from_utf8_lossy(&annotations.stdout)
            .contains("file=selected.rs,line=1,col=1,title=")
    );
    let patch = fs::read_to_string(root.join("out.patch")).unwrap();
    for (code, id, kind, confidence) in mappings {
        let finding = findings
            .iter()
            .find(|finding| finding["pattern_id"] == id)
            .unwrap();
        assert_eq!(finding["file"], "selected.rs");
        assert_eq!(finding["content"], line);
        assert_eq!(finding["confidence"], confidence);
        assert_eq!(
            finding["evidence"],
            serde_json::json!({"kind": kind, "code": code, "column": 1})
        );
        assert!(markdown.contains(code));
        assert!(patch.contains(id));
    }
    let advisory_only = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "selected.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--strict",
            "--ignore-rule",
            "P-RUST-LET-UNDERSCORE-LOCK,P-RUST-LET-UNDERSCORE-FUTURE,P-RUST-UNUSED-IO-AMOUNT,P-RUST-STATIC-MUT-REFERENCE",
        ],
    );
    assert!(advisory_only.status.success(), "{advisory_only:?}");
}

#[test]
fn cargo_diagnostics_reject_oversized_records_before_writing_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("selected.rs"), "fn check() {}").unwrap();
    let capture = root.join("cargo.jsonl");
    let record = json!({"reason":"compiler-artifact","padding":"x".repeat(4 * 1024 * 1024)});
    write_cargo_capture(&capture, &[record], Some(true));
    let output = doctor(
        root,
        &[
            "--path",
            "selected.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
            "--markdown-report",
            "report.md",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("cargo.jsonl:1: Cargo record exceeds 4194304 byte limit")
    );
    assert!(!root.join("report.md").exists());
}

// The fixture deliberately uses paths beyond Windows/macOS default limits.
#[cfg(target_os = "linux")]
#[test]
fn cargo_diagnostics_reject_expanded_finding_evidence_before_reports() {
    use std::io::{BufWriter, Write};

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let parent = (0..12)
        .map(|_| "a".repeat(245))
        .collect::<std::path::PathBuf>();
    let path = parent.join("source.rs");
    fs::create_dir_all(root.join(parent)).unwrap();
    fs::write(root.join(&path), "// x\n".repeat(12_000)).unwrap();
    let capture = root.join("capture.jsonl");
    let mut writer = BufWriter::new(fs::File::create(&capture).unwrap());
    // Unique short span texts fit the capture's retained observation budget,
    // but repeating the selected path in every expanded finding does not.
    for line in 1..=12_000 {
        writeln!(
            writer,
            "{}",
            compiler_message("clippy::cast_possible_truncation", &path, line, 1, "// x")
        )
        .unwrap();
    }
    writeln!(writer, r#"{{"reason":"build-finished","success":true}}"#).unwrap();
    writer.flush().unwrap();
    drop(writer);
    fs::write(root.join("report.csv"), "previous report\n").unwrap();
    let output = doctor(
        root,
        &[
            "--path",
            ".",
            "--cargo-diagnostics",
            "capture.jsonl",
            "--summary-only",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("imported finding evidence exceeds 33554432 byte budget")
    );
    assert_eq!(
        fs::read_to_string(root.join("report.csv")).unwrap(),
        "previous report\n"
    );
    assert!(!root.join("report.md").exists());
}

#[test]
fn cargo_diagnostics_require_contiguous_highlight_for_discarded_option() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = Path::new("selected.rs");
    let line = "fn run() { operation().ok(); }";
    fs::write(root.join(source), format!("{line}\n")).unwrap();
    let start = line.find("operation()").unwrap() + 1;
    let end = start + "operation().ok();".len();
    let mut message = compiler_message("unused_results", source, 1, start, line);
    message["message"]["message"] = json!("unused result of type `Option<()>`");
    message["message"]["spans"][0]["text"][0]["highlight_start"] = json!(start);
    message["message"]["spans"][0]["text"][0]["highlight_end"] = json!(end);

    let capture = root.join("cargo.jsonl");
    let args = [
        "--path",
        "selected.rs",
        "--cargo-diagnostics",
        "cargo.jsonl",
        "--json",
    ];
    let count_imports = |message: &Value| {
        write_cargo_capture(&capture, std::slice::from_ref(message), Some(true));
        let output = doctor(root, &args);
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["evidence"]["code"] == "unused_results")
            .count()
    };
    assert_eq!(count_imports(&message), 1);
    message["message"]["spans"][0]["column_start"] = json!(1);
    assert_eq!(count_imports(&message), 0);
}

#[test]
fn cargo_diagnostics_bound_highlight_parser_and_skip_unselected_fragments() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let line = "fn check() {}";
    fs::write(root.join("selected.rs"), line).unwrap();
    let deep = format!("{}read().ok(){};", "{".repeat(3500), "}".repeat(3500));
    let mut message = compiler_message("unused_results", Path::new("selected.rs"), 1, 1, &deep);
    message["message"]["message"] = json!("unused result of type `Option<u8>`");
    message["message"]["spans"][0]["text"][0]["highlight_start"] = json!(1);
    message["message"]["spans"][0]["text"][0]["highlight_end"] = json!(deep.len() + 1);
    let capture = root.join("cargo.jsonl");
    write_cargo_capture(&capture, &[message.clone()], Some(true));
    let args = [
        "--path",
        "selected.rs",
        "--cargo-diagnostics",
        "cargo.jsonl",
        "--json",
    ];
    let output = doctor(root, &args);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("AST delimiter nesting exceeds safety limit")
    );
    let mut unselected_delimiter = message.clone();
    unselected_delimiter["message"]["spans"][0]["file_name"] = json!("unselected.rs");
    let recursive = format!("{}read().ok();", "return ".repeat(1024));
    message["message"]["spans"][0]["text"][0]["text"] = json!(recursive);
    message["message"]["spans"][0]["text"][0]["highlight_end"] = json!(recursive.len() + 1);
    write_cargo_capture(&capture, &[message.clone()], Some(true));
    let output = doctor(root, &args);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("AST recursive expression tokens exceed safety limit")
    );
    message["message"]["spans"][0]["file_name"] = json!("unselected.rs");
    write_cargo_capture(
        &capture,
        &[
            unselected_delimiter,
            message,
            compiler_message("let_underscore_lock", Path::new("selected.rs"), 1, 1, line),
        ],
        Some(true),
    );
    let output = doctor(root, &args);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["evidence"]["code"],
        "let_underscore_lock"
    );
}

#[test]
fn cargo_diagnostics_fail_closed_and_keep_findings_from_failed_builds() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = Path::new("selected.rs");
    let line = "pub fn check() {}";
    fs::write(root.join(source), line).unwrap();
    let capture = root.join("cargo.jsonl");
    let message = compiler_message("let_underscore_lock", source, 1, 1, line);
    let args = [
        "hygiene",
        "--path",
        "selected.rs",
        "--cargo-diagnostics",
        "cargo.jsonl",
        "--json",
    ];
    write_cargo_capture(&capture, std::slice::from_ref(&message), Some(false));
    let output = doctor(root, &args);
    assert_eq!(output.status.code(), Some(2));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["cargo_diagnostics"]["build_succeeded"], false);
    assert_eq!(report["total_findings"], 1);

    write_cargo_capture(&capture, std::slice::from_ref(&message), None);
    let incomplete = fs::read_to_string(&capture).unwrap();
    let finished = serde_json::json!({"reason":"build-finished", "success":true});
    for (input, expected_error) in [
        (incomplete, "missing Cargo build-finished"),
        ("not json".to_owned(), "cargo.jsonl:1"),
        (format!("{finished}\n{message}"), "unexpected record after"),
    ] {
        fs::write(&capture, input).unwrap();
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected_error));
    }

    write_cargo_capture(&capture, &[message], Some(true));
    let original = fs::read(&capture).unwrap();
    let mut overwrite = args.to_vec();
    overwrite.extend(["--csv", "cargo.jsonl"]);
    assert_eq!(doctor(root, &overwrite).status.code(), Some(2));
    assert_eq!(fs::read(&capture).unwrap(), original);

    fs::write(root.join(source), "pub fn changed() {}").unwrap();
    let stale = doctor(root, &args);
    assert_eq!(stale.status.code(), Some(2));
    assert!(stale.stdout.is_empty());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("does not match selected source"));

    let staged = doctor(
        root,
        &["hygiene", "--staged", "--cargo-diagnostics", "cargo.jsonl"],
    );
    assert_eq!(staged.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&staged.stderr).contains("working-tree evidence"));
}

#[test]
fn lexical_test_modules_do_not_hide_feature_or_adjacent_production_code() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = r#"pub mod feature_path {
    #[cfg(any(test, feature = "extra"))]
    mod tests {
        pub fn from_feature() { Some(3).unwrap(); }
    }
}
mod test {} pub mod shipped {
    pub fn adjacent() { Some(3).unwrap(); }
}
#[cfg(all(test, feature = "extra"))]
mod mixed_test {
    mod nested { pub fn fixture() { Some(3).unwrap(); } }
}
pub mod conventional {
    mod tests { pub fn fixture() { Some(3).unwrap(); } }
}
#[cfg_attr(feature = "extra", cfg(test))]
mod tests {
    pub fn conditional() { Some(3).unwrap(); }
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    fs::write(root.join("source.rs"), source).unwrap();
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "source.rs",
            "--rule",
            "P-ZERO-PANIC-PROD",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [4, 8, 19],
        "{report}"
    );
}

#[test]
fn lexical_test_functions_keep_their_full_bodies_without_hiding_production_siblings() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = r#"#[cfg(test)]
fn array_fixture() -> [u8; 1]
{
    [Some(1).unwrap()]
}
#[test]
fn smoke() {} pub fn shipped() {
    Some(2).unwrap();
}
pub struct Sample;
impl Sample {
    #[cfg(test)]
    fn helper() -> [u8; 1]
    {
        [Some(3).unwrap()]
    }
}
pub trait Review {
    #[cfg(test)]
    fn helper() -> [u8; 1]
    {
        [Some(4).unwrap()]
    }
    #[cfg(test)]
    fn empty() {} fn shipped() {
        Some(5).unwrap();
    }
}
"#;
    syn::parse_file(source).expect("valid Rust syntax");
    fs::write(root.join("source.rs"), source).unwrap();
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "source.rs",
            "--rule",
            "P-ZERO-PANIC-PROD",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [8, 26],
        "{report}"
    );
}

#[test]
fn conflicting_targets_and_failure_thresholds_are_rejected() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cases: &[&[&str]] = &[
        &["hygiene", "--changed", "--path", "missing.rs", "--json"],
        &["hygiene", "--crate", "product", "--all-modules"],
        &["hygiene", "--staged", "--diff", "HEAD"],
        &["hygiene", "--all", "--all-modules"],
        &["hotspots", "--path", ".", "--all"],
        &["hygiene", "--strict", "--fail-on", "P0"],
    ];
    for args in cases {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("mutually exclusive"),
            "{args:?}"
        );
    }
}

#[test]
fn invalid_options_cannot_change_the_scan_or_consume_another_flag() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), "include!(\"local.rs\");\n").unwrap();
    let cases: &[&[&str]] = &[
        &["hygiene", "hotspots", "--path", "source.rs"],
        &["hotspots", "hygiene", "--path", "source.rs"],
        &["--path", "missing.rs", "--path", "source.rs"],
        &["--path", "source.rs", "--csv", "--strict"],
        &["--path", "source.rs", "--ignore-rule", "--strict"],
        &["--path", "source.rs", "--ignore-rule", ","],
        &["--path", "source.rs", "--fail-on", "P2", "--fail-on", "P0"],
        &["--path", ""],
    ];
    for args in cases {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    assert!(!root.join("--strict").exists());
}

#[test]
fn markdown_keeps_distinct_diagnostic_causes_and_escapes_prose() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nalpha = '1'\nbeta = '1'\n",
    )
    .unwrap();
    fs::write(
        root.join("source.rs"),
        "use alpha::A; use beta::B;\ninclude!(\"<tag>.rs\");\n",
    )
    .unwrap();
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--json",
            "--markdown-report",
            "out.md",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["total_findings"], 3);
    let markdown = fs::read_to_string(root.join("out.md")).unwrap();
    assert!(markdown.contains("| Diagnostic | Recommendation |"));
    assert!(markdown.contains("Non-test file references 'alpha'"));
    assert!(markdown.contains("Non-test file references 'beta'"));
    assert!(markdown.contains("&lt;tag&gt;.rs"));
    assert!(markdown.contains("\\[dev-dependencies\\]"));
}

#[cfg(unix)]
#[test]
fn text_reports_keep_untrusted_path_data_on_one_line() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let name = "source\n::warning::not-an-annotation.rs";
    fs::write(root.join(name), "include!(\"local.rs\");\n").unwrap();

    let output = doctor(root, &["--path", name, "--github-annotations"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("source\\n::warning::not-an-annotation.rs"));
    assert!(!text.contains("\n::warning::not-an-annotation"));
    assert!(text.contains("file=source%0A%3A%3Awarning"));

    let output = doctor(root, &["hotspots", "--path", name]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("source\\n::warning::not-an-annotation.rs"));
    assert!(!text.contains("\n::warning::not-an-annotation"));

    let missing = "missing\n::warning::not-an-error.rs";
    let output = doctor(root, &["--path", missing]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("missing\\n::warning::not-an-error.rs"));
    assert!(!error.contains("\n::warning::not-an-error.rs"));
}

#[test]
fn markdown_and_csv_include_every_json_finding_in_a_dense_parallel_scan() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    let source = (0..48)
        .map(|index| {
            format!("fn example_{index}(v: Option<u8>) {{ v.expect(\"данные | запись\"); }}\n")
        })
        .collect::<String>();
    for file in 0..32 {
        fs::write(root.join(format!("src/module_{file:02}.rs")), &source).unwrap();
    }

    let run = |threads, csv, markdown| {
        let output = doctor(
            root,
            &[
                "--path",
                "src",
                "--threads",
                threads,
                "--json",
                "--csv",
                csv,
                "--markdown-report",
                markdown,
            ],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let serial = run("1", "serial.csv", "serial.md");
    let parallel = run("4", "parallel.csv", "parallel.md");
    assert_eq!(serial, parallel);
    for extension in ["csv", "md"] {
        assert_eq!(
            fs::read(root.join(format!("serial.{extension}"))).unwrap(),
            fs::read(root.join(format!("parallel.{extension}"))).unwrap(),
        );
    }

    let report: Value = serde_json::from_slice(&serial).unwrap();
    assert_eq!(report["scanned_files"], 32);
    assert_eq!(report["ast_parse_failures"], json!([]));
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 32 * 48);
    let mut csv = csv::Reader::from_path(root.join("serial.csv")).unwrap();
    let records = csv.records().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(records.len(), findings.len());

    let markdown = fs::read_to_string(root.join("serial.md")).unwrap();
    let markdown_locations: Vec<_> = markdown
        .lines()
        .filter_map(|line| {
            let code = line.strip_prefix("| `src/")?;
            Some(code.split_once("` | ").unwrap().0)
        })
        .collect();
    assert_eq!(markdown_locations.len(), findings.len());
    assert!(!markdown.contains("more occurrences"));
    for ((finding, record), location) in findings.iter().zip(records).zip(markdown_locations) {
        let file = finding["file"].as_str().unwrap();
        let line = finding["line"].as_u64().unwrap();
        assert_eq!(record.get(0), finding["pattern_id"].as_str());
        assert_eq!(record.get(3), Some(file));
        assert_eq!(record.get(4), Some(line.to_string().as_str()));
        assert_eq!(
            location,
            format!("{}:{line}", file.strip_prefix("src/").unwrap())
        );
    }
}

#[test]
fn staged_scan_uses_index_blobs_and_patches_them() {
    let dir = TempDir::new().expect("temporary Git repository");
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let bad = b"mod other;\ninclude!(\"handwritten.rs\");\n";
    let clean = b"fn run() {}\n";
    let unicode = "const LABEL: &str = \"данные\";\r\ninclude!(\"local.rs\");";
    fs::write(root.join("staged bad.rs"), bad).unwrap();
    fs::write(root.join("staged clean.rs"), clean).unwrap();
    fs::write(root.join("missing.rs"), bad).unwrap();
    fs::write(root.join("a empty.rs"), "").unwrap();
    fs::write(root.join("b unicode.rs"), unicode).unwrap();
    git(
        root,
        &[
            "add",
            "--",
            "staged bad.rs",
            "staged clean.rs",
            "missing.rs",
            "a empty.rs",
            "b unicode.rs",
        ],
    );
    fs::write(root.join("staged bad.rs"), clean).unwrap();
    fs::write(root.join("staged clean.rs"), bad).unwrap();
    fs::remove_file(root.join("missing.rs")).unwrap();

    let output = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 5);
    assert_eq!(report["findings"].as_array().unwrap().len(), 3);
    assert_eq!(report["findings"][0]["file"], "b unicode.rs");
    assert_eq!(report["findings"][0]["line"], 2);
    assert_eq!(report["findings"][1]["file"], "missing.rs");
    assert_eq!(report["findings"][2]["file"], "staged bad.rs");

    let output = doctor(root, &["--staged", "--patch", "staged.patch"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    git(root, &["apply", "--cached", "--check", "staged.patch"]);
}

#[test]
fn staged_batch_invalid_utf8_fails_without_a_partial_report() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(root.join("a.rs"), "include!(\"local.rs\");\n").unwrap();
    fs::write(root.join("b.rs"), [0xff]).unwrap();
    fs::write(root.join("c.rs"), "fn still_valid() {}").unwrap();
    git(root, &["add", "--", "a.rs", "b.rs", "c.rs"]);

    for args in [
        &["--staged", "--strict", "--json"][..],
        &["hotspots", "--staged", "--json"][..],
    ] {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        assert!(
            error.contains("b.rs:") && error.contains("utf-8"),
            "{error}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn deep_working_manifest_lookup_does_not_copy_missing_ancestor_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let chain = vec!["d".repeat(12); 256].join("/");
    for i in 0..100 {
        let path = root.join(format!("branch_{i:03}")).join(&chain);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("source.rs"), "use helper::Fixture;\n").unwrap();
    }
    let args = ["--path", ".", "--threads", "1", "--json"];
    let output = doctor(root, &args);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 100);
    assert_eq!(report["total_findings"], 0);

    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = \"1\"\n",
    )
    .unwrap();
    fs::write(
        root.join("branch_001/Cargo.toml"),
        "[dependencies]\nhelper = \"1\"\n",
    )
    .unwrap();
    let output = doctor(root, &args);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 100);
    assert_eq!(report["total_findings"], 99);
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| {
                finding["pattern_id"] == "P-DEV-DEP-PROD-LEAK"
                    && !finding["file"].as_str().unwrap().starts_with("branch_001/")
            })
    );
}

#[cfg(target_os = "linux")]
#[test]
fn deep_staged_manifest_lookup_retains_only_actual_manifest_contexts() {
    use std::io::{BufWriter, Write};
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "baseline",
        ],
    );
    fs::write(root.join("blob"), "use helper::Fixture;\n").unwrap();
    let oid = command(root, "git", &["hash-object", "-w", "blob"]);
    assert!(oid.status.success());
    let oid = std::str::from_utf8(&oid.stdout).unwrap().trim();
    let mut update = Command::new("git")
        .current_dir(root)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = BufWriter::new(update.stdin.take().unwrap());
    let descendants = "d/".repeat(1000);
    for i in 0..120 {
        write!(
            input,
            "100644 {oid}\tbranch_{i:03}/{descendants}source.rs\0"
        )
        .unwrap();
    }
    input.flush().unwrap();
    drop(input);
    assert!(update.wait().unwrap().success());
    // Index-only sources have no ancestor manifests in the first snapshot.
    let args = ["--staged", "--threads", "1", "--json"];
    let output = doctor(root, &args);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 120);
    assert_eq!(report["total_findings"], 0);

    // A real root dependency context is shared by all branches except the
    // one with its own nearer manifest, even without working-tree sources.
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = \"1\"\n",
    )
    .unwrap();
    fs::create_dir(root.join("branch_001")).unwrap();
    fs::write(
        root.join("branch_001/Cargo.toml"),
        "[dependencies]\nhelper = \"1\"\n",
    )
    .unwrap();
    git(root, &["add", "--", "Cargo.toml", "branch_001/Cargo.toml"]);
    let output = doctor(root, &args);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 120);
    assert_eq!(report["total_findings"], 119);
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| {
                finding["pattern_id"] == "P-DEV-DEP-PROD-LEAK"
                    && !finding["file"].as_str().unwrap().starts_with("branch_001/")
            })
    );
}

#[test]
fn staged_scan_uses_index_manifests() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    for owner in ["first", "second"] {
        fs::create_dir_all(root.join(owner).join("src")).unwrap();
        fs::write(
            root.join(owner).join("src/lib.rs"),
            "use helper::Fixture;\n",
        )
        .unwrap();
    }
    let manifests = ["first", "second"].map(|owner| root.join(owner).join("Cargo.toml"));
    let prod = "[dependencies]\nhelper = \"1\"\n";
    let dev = "[dev-dependencies]\nhelper = \"1\"\n";
    for (staged, working, expected_file) in [
        ([dev, prod], [prod, dev], Some("first/src/lib.rs")),
        ([prod, dev], [dev, prod], Some("second/src/lib.rs")),
        ([prod, prod], [dev, dev], None),
    ] {
        for (path, content) in manifests.iter().zip(staged) {
            fs::write(path, content).unwrap();
        }
        git(root, &["add", "--all"]);
        for (path, content) in manifests.iter().zip(working) {
            fs::write(path, content).unwrap();
        }
        let output = doctor(root, &["--staged", "--strict", "--json"]);
        let expected = i32::from(expected_file.is_some());
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scanned_files"], 2);
        assert_eq!(report["total_findings"], expected);
        if let Some(file) = expected_file {
            assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
            assert_eq!(report["findings"][0]["file"], file);
        }
    }

    // One bad staged manifest stops the entire scan, even with a valid
    // working-tree version and already-loaded manifests in the same batch.
    fs::write(&manifests[1], [0xff]).unwrap();
    git(root, &["add", "--", "second/Cargo.toml"]);
    fs::write(&manifests[1], prod).unwrap();
    let output = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!(
        "{}: invalid utf-8",
        Path::new("second").join("Cargo.toml").display()
    )));
}

#[test]
fn staged_manifest_only_review_uses_index_context_and_nested_boundaries() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let regular = "[dependencies]\nhelper = '1'\n";
    let dev = "[dev-dependencies]\nhelper = '1'\n";
    for owner in [
        "owner",
        "owner/added",
        "owner/removed",
        "owner/shield",
        "other",
    ] {
        let path = root.join(owner);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(path.join("src/lib.rs"), "use helper::Thing;\n").unwrap();
        if owner != "owner/added" {
            fs::write(path.join("Cargo.toml"), regular).unwrap();
        }
    }
    // A shielded invalid Rust file must not be pulled into the gate.
    fs::write(root.join("owner/shield/src/lib.rs"), "fn incomplete(").unwrap();
    git(root, &["add", "--all"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for owner in ["owner", "owner/added"] {
        fs::write(root.join(owner).join("Cargo.toml"), dev).unwrap();
    }
    fs::remove_file(root.join("owner/removed/Cargo.toml")).unwrap();
    // A version-only edit in an independent crate must not expand its sources.
    fs::write(
        root.join("other/Cargo.toml"),
        "[dependencies]\nhelper = '2'\n",
    )
    .unwrap();
    git(root, &["add", "--all"]);
    // Working-tree rollback of the sources and manifests must be irrelevant.
    fs::write(root.join("owner/Cargo.toml"), regular).unwrap();
    fs::write(root.join("owner/removed/Cargo.toml"), regular).unwrap();
    fs::write(root.join("owner/src/lib.rs"), "fn clean() {}\n").unwrap();
    let output = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 3);
    assert_eq!(report["ast_parse_failures"], json!([]));
    let actual = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            assert_eq!(finding["pattern_id"], "P-DEV-DEP-PROD-LEAK");
            finding["file"].as_str().unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [
            "owner/added/src/lib.rs",
            "owner/removed/src/lib.rs",
            "owner/src/lib.rs"
        ]
    );
    let hotspots = doctor(root, &["hotspots", "--staged", "--json"]);
    assert!(hotspots.status.success(), "{hotspots:?}");
    let ranked: Value = serde_json::from_slice(&hotspots.stdout).unwrap();
    assert_eq!(ranked["selected_files"], 0);
}

#[test]
fn staged_manifest_only_malformed_context_fails_closed_and_allows_repair() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(root.join("lib.rs"), "use helper::Thing;\n").unwrap();
    fs::write(root.join("Cargo.toml"), "[dependencies]\nhelper = '1'\n").unwrap();
    git(root, &["add", "--all"]);
    let commit = [
        "-c",
        "user.name=Doctor Test",
        "-c",
        "user.email=doctor@example.invalid",
        "commit",
        "-qm",
        "baseline",
    ];
    git(root, &commit);
    fs::write(root.join("Cargo.toml"), [0xff]).unwrap();
    git(root, &["add", "Cargo.toml"]);
    fs::write(root.join("Cargo.toml"), "[dependencies]\nhelper = '1'\n").unwrap();
    let failed = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(failed.status.code(), Some(2), "{failed:?}");
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("Cargo.toml"));
    git(root, &commit);
    git(root, &["add", "Cargo.toml"]);
    let repaired = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(repaired.status.code(), Some(0), "{repaired:?}");
    let report: Value = serde_json::from_slice(&repaired.stdout).unwrap();
    assert_eq!(report["scanned_files"], 1);
    assert_eq!(report["total_findings"], 0);
    git(root, &commit);
    fs::write(root.join("Cargo.toml"), "[dependencies]\nhelper = '2'\n").unwrap();
    git(root, &["add", "Cargo.toml"]);
    let unchanged = doctor(root, &["--staged", "--strict", "--json"]);
    assert!(unchanged.status.success(), "{unchanged:?}");
    let report: Value = serde_json::from_slice(&unchanged.stdout).unwrap();
    assert_eq!(report["scanned_files"], 0);
}

#[test]
fn malformed_selected_manifests_fail_the_scan() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir(root.join("owner")).unwrap();
    fs::write(root.join("owner/lib.rs"), "use helper::Fixture;\n").unwrap();
    let manifest = root.join("owner/Cargo.toml");
    fs::write(&manifest, "[dev-dependencies]\nhelper = \"1\"\n").unwrap();
    git(root, &["add", "owner"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    fs::write(&manifest, "[dev-dependencies\n").unwrap();
    for selector in [&["--diff", "HEAD", "--only-new"][..], &["--path", "owner"]] {
        let args = [selector, &["--json"]].concat();
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains(&Path::new("owner").join("Cargo.toml").display().to_string()),
            "{stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn git_root_preserves_native_path_bytes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = TempDir::new().unwrap();
    let root = dir.path().join(OsStr::from_bytes(b"doctor-\xff "));
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "--template="]);
    fs::write(root.join("lib.rs"), "include!(\"file.rs\");\n").unwrap();
    git(&root, &["add", "lib.rs"]);
    let output = doctor(&root, &["--staged", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["findings"][0]["file"], "lib.rs");
}

#[cfg(unix)]
#[test]
fn report_paths_distinguish_backslashes_from_directories() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = r"src\item.rs";
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/item.rs"), "fn clean() {}\n").unwrap();
    fs::write(root.join(path), "include!(\"local.rs\");\n").unwrap();
    let output = doctor(root, &["--path", ".", "--patch", "review.patch", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["findings"][0]["file"], path);
    git(root, &["apply", "--check", "review.patch"]);
    let output = doctor(root, &["hotspots", "--path", path, "--json"]);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["files"][0]["file"], path);
}

#[cfg(unix)]
#[test]
fn lossy_source_names_fail_before_writing_a_report() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = std::ffi::OsStr::from_bytes(b"source-\xff.rs");
    fs::write(root.join(path), "fn run() {}\n").unwrap();
    let output = doctor(root, &["--path", ".", "--csv", "report.csv"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!root.join("report.csv").exists());
}

#[cfg(unix)]
#[test]
fn changed_and_diff_skip_symlinked_rust_files() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(root.join("tracked.rs"), "fn run() {}\n").unwrap();
    git(root, &["add", "tracked.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    let external = TempDir::new().unwrap();
    let source = external.path().join("source.rs");
    fs::write(&source, "include!(\"external.rs\");\n").unwrap();
    fs::remove_file(root.join("tracked.rs")).unwrap();
    for name in ["tracked.rs", "untracked.rs"] {
        std::os::unix::fs::symlink(&source, root.join(name)).unwrap();
    }
    for selector in [&["--changed"][..], &["--diff", "HEAD"]] {
        let args = [selector, &["--strict", "--json"]].concat();
        let output = doctor(root, &args);
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scanned_files"], 0);
    }
}

#[test]
fn invalid_ref_and_thresholds_preserve_exit_codes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let output = doctor(root, &["--diff", "missing-test-ref", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing-test-ref"));

    fs::write(root.join("service.rs"), b"include!(\"handwritten.rs\");\nfn allowed(scope: PermissionScope) -> bool {\n    match scope {\n        PermissionScope::None => true,\n        _ => false,\n    }\n}\n").unwrap();
    for (level, expected) in [("P0", 0), ("P1", 1), ("P2", 1)] {
        for json in [false, true] {
            let mut args = vec!["--path", "service.rs", "--fail-on", level];
            if json {
                args.push("--json");
            }
            let output = doctor(root, &args);
            assert_eq!(
                output.status.code(),
                Some(expected),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            if json {
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(report["findings"][0]["pattern_id"], "P-ZERO-INCLUDE");
                assert_eq!(report["scope"], "code_quality");
                assert_eq!(report["total_findings"], 1);
            }
        }
    }
    let output = doctor(
        root,
        &[
            "--path",
            "service.rs",
            "--strict",
            "--ignore-rule",
            "P-ZERO-INCLUDE",
            "--github-annotations",
        ],
    );
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("P-FAIL-CLOSED"));
    let advisory = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "service.rs",
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(advisory.status.success(), "{advisory:?}");
    let report: Value = serde_json::from_slice(&advisory.stdout).unwrap();
    assert_eq!(report["scope"], "including_contract_review");
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["pattern_id"] == "P-FAIL-CLOSED")
    );
}

#[test]
fn patch_rejects_git_metadata_and_outside_paths_before_writing_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let outside = TempDir::new().unwrap();
    let external = outside.path().join("external.rs");
    fs::write(&external, "include!(\"local.rs\");\n").unwrap();
    fs::write(root.join(".git/source.rs"), "include!(\"local.rs\");\n").unwrap();

    for path in [".git/source.rs", external.to_str().unwrap()] {
        let output = doctor(
            root,
            &[
                "--path",
                path,
                "--csv",
                "out.csv",
                "--markdown-report",
                "out.md",
                "--patch",
                "out.patch",
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--patch requires safe"));
        assert!(output.stdout.is_empty());
        for report in ["out.csv", "out.md", "out.patch"] {
            assert!(!root.join(report).exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn patch_rejects_working_tree_symlinks_but_preserves_staged_blob_semantics() {
    use std::os::unix::fs::symlink;
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/source.rs"), "include!(\"local.rs\");\n").unwrap();
    fs::write(root.join("alias.rs"), "include!(\"local.rs\");\n").unwrap();
    git(root, &["add", "alias.rs"]);
    fs::remove_file(root.join("alias.rs")).unwrap();
    symlink("real/source.rs", root.join("alias.rs")).unwrap();
    symlink("real", root.join("linked")).unwrap();
    for path in ["alias.rs", "linked/source.rs"] {
        let output = doctor(
            root,
            &["--path", path, "--csv", "out.csv", "--patch", "out.patch"],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("symbolic link"));
        assert!(!root.join("out.csv").exists());
        assert!(!root.join("out.patch").exists());
    }

    let output = doctor(root, &["--staged", "--patch", "staged.patch"]);
    assert!(output.status.success(), "{output:?}");
    git(root, &["apply", "--cached", "--check", "staged.patch"]);
}

#[test]
fn large_staged_patch_keeps_all_suggestions_and_is_worker_deterministic() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir(root.join("src")).unwrap();
    let mut source = String::new();
    for index in 0..64 {
        source.push_str(&format!(
            "fn example_{index}() {{ let _ = load(\"данные\").unwrap(); }}\r\n"
        ));
    }
    source.push_str("// no final newline");
    for index in 0..24 {
        fs::write(root.join(format!("src/source {index:02}.rs")), &source).unwrap();
    }
    git(root, &["add", "--", "src"]);
    let working = root.join("src/source 00.rs");
    fs::write(&working, "fn working_only() {}\n").unwrap();
    let run = |threads, patch| {
        let output = doctor(
            root,
            &["--staged", "--threads", threads, "--patch", patch, "--json"],
        );
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    let serial = run("1", "serial.patch");
    assert_eq!(serial, run("4", "parallel.patch"));
    let patch = fs::read_to_string(root.join("serial.patch")).unwrap();
    assert_eq!(
        patch,
        fs::read_to_string(root.join("parallel.patch")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(&working).unwrap(),
        "fn working_only() {}\n"
    );
    let report: Value = serde_json::from_slice(&serial).unwrap();
    assert_eq!(report["scanned_files"], 24);
    assert_eq!(report["ast_parse_failures"], json!([]));
    let suggested = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["suggested_fix"].is_string())
        .count();
    assert!(suggested >= 24 * 64);
    assert_eq!(
        patch
            .lines()
            .filter(|line| line.starts_with("+// REMEDIATION"))
            .count(),
        suggested
    );
    assert_eq!(patch.matches("\\ No newline at end of file").count(), 24);
    assert!(patch.contains("данные"));
    git(root, &["apply", "--cached", "--check", "serial.patch"]);
}

#[cfg(unix)]
#[test]
fn patch_streams_quoted_unicode_paths_that_git_can_read() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = "data\té\".rs";
    fs::write(root.join(source), "include!(\"local.rs\");\n").unwrap();
    let output = doctor(root, &["--path", source, "--patch", "quoted.patch"]);
    assert!(output.status.success(), "{output:?}");
    let patch = fs::read_to_string(root.join("quoted.patch")).unwrap();
    let mut lines = patch.lines();
    assert_eq!(lines.next(), Some(r#"--- "a/data\011\303\251\042.rs""#));
    assert_eq!(lines.next(), Some(r#"+++ "b/data\011\303\251\042.rs""#));
    git(root, &["apply", "--check", "quoted.patch"]);
}

#[test]
fn patch_preserves_crlf_and_missing_final_newline() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let original = b"fn run() {\r\n    let _ = dangerous_operation().unwrap();\r\n}";
    fs::write(root.join("source file.rs"), original).unwrap();
    let output = doctor(root, &["--path", "source file.rs", "--patch", "out.patch"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    git(root, &["apply", "--check", "out.patch"]);
    git(root, &["apply", "out.patch"]);
    let patched = fs::read(root.join("source file.rs")).unwrap();
    assert!(patched.starts_with(original));
    assert!(String::from_utf8_lossy(&patched).contains("// REMEDIATION (P-ANTI-SWALLOW, line 2):"));
    assert!(
        String::from_utf8_lossy(&patched).contains("// REMEDIATION (P-ZERO-PANIC-PROD, line 2):")
    );
}

#[test]
fn changed_and_diff_select_complete_working_tree_files() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(root.join("tracked.rs"), b"fn original() {}\n").unwrap();
    git(root, &["add", "--", "tracked.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    fs::write(root.join("tracked.rs"), b"include!(\"tracked.rs\");\n").unwrap();
    fs::write(root.join("untracked.rs"), b"include!(\"untracked.rs\");\n").unwrap();

    let changed = doctor(root, &["--changed", "--json"]);
    assert!(
        changed.status.success(),
        "{}",
        String::from_utf8_lossy(&changed.stderr)
    );
    let changed: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(changed["scanned_files"], 2);
    assert_eq!(changed["findings"][0]["file"], "tracked.rs");
    assert_eq!(changed["findings"][1]["file"], "untracked.rs");

    let diff = doctor(root, &["--diff", "HEAD", "--json"]);
    assert!(
        diff.status.success(),
        "{}",
        String::from_utf8_lossy(&diff.stderr)
    );
    let diff: Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert_eq!(diff["scanned_files"], 1);
    assert_eq!(diff["findings"][0]["file"], "tracked.rs");
}

#[test]
fn git_snapshot_reports_keep_rule_batches_and_baselines_in_sync() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir(root.join("reports")).unwrap();
    let existing = "include!(\"existing.rs\");\n";
    let clean = "fn sample() {}\n";
    let notice = "#[allow(clippy::too_many_arguments)]\nfn sample() {}\n";
    let include = |name| format!("include!(\"{name}.rs\");\n");
    fs::write(root.join("fixture.rs"), existing).unwrap();
    fs::write(root.join("notice.rs"), clean).unwrap();
    fs::write(root.join("third.rs"), clean).unwrap();
    git(root, &["add", "--", "*.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    let staged = format!("{existing}{}", include("index"));
    fs::write(root.join("fixture.rs"), staged).unwrap();
    fs::write(root.join("notice.rs"), notice).unwrap();
    fs::write(root.join("third.rs"), include("third")).unwrap();
    git(root, &["add", "--", "*.rs"]);

    let working = format!("\n{existing}{}", include("working"));
    fs::write(root.join("fixture.rs"), &working).unwrap();
    fs::write(root.join("untracked.rs"), include("untracked")).unwrap();
    let index = || command(root, "git", &["diff", "--cached", "--raw"]).stdout;
    let original_index = index();

    for (selector, staged, working_untracked, only_new) in [
        (&["--staged"][..], true, false, false),
        (&["--diff", "HEAD"][..], false, false, false),
        (&["--changed"][..], false, true, false),
        (&["--diff", "HEAD", "--only-new"][..], false, false, true),
        (&["--changed", "--only-new"][..], false, true, true),
    ] {
        let run = |threads| {
            let args = [
                selector,
                &[
                    "--strict",
                    "--threads",
                    threads,
                    "--json",
                    "--csv",
                    "reports/out.csv",
                    "--markdown-report",
                    "reports/out.md",
                    "--patch",
                    "reports/out.patch",
                ],
            ]
            .concat();
            let output = doctor(root, &args);
            assert_eq!(output.status.code(), Some(1), "{selector:?}: {output:?}");
            let reports = ["csv", "md", "patch"]
                .map(|ext| fs::read(root.join(format!("reports/out.{ext}"))).unwrap());
            (output.stdout, reports)
        };

        let (json, [csv, markdown, patch]) = run("1");
        let (parallel_json, parallel_reports) = run("4");
        assert_eq!(json, parallel_json);
        assert_eq!([&csv, &markdown, &patch], parallel_reports.each_ref());
        let report: Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(report["scanned_files"], 3 + usize::from(working_untracked));
        assert_eq!(report["ast_parse_failures"], json!([]));
        assert_eq!(report["scope"], "code_quality");
        if only_new {
            assert_eq!(report["baseline"]["existing_findings"], 1);
        } else {
            assert!(report["baseline"].is_null());
        }

        let include_id = "P-ZERO-INCLUDE";
        let notice_id = "P-LINT-SUPPRESSION";
        let index_or_working_line = if staged { 2 } else { 3 };
        let mut expected = vec![
            ("fixture.rs", index_or_working_line, include_id),
            ("notice.rs", 1, notice_id),
            ("third.rs", 1, include_id),
        ];
        if !only_new {
            expected.push(("fixture.rs", index_or_working_line - 1, include_id));
        }
        if working_untracked {
            expected.push(("untracked.rs", 1, include_id));
        }
        expected.sort_unstable();
        let findings = report["findings"].as_array().unwrap();
        assert_eq!(report["total_findings"], expected.len());
        let mut json_locations = findings
            .iter()
            .map(|item| {
                (
                    item["file"].as_str().unwrap(),
                    item["line"].as_u64().unwrap(),
                    item["pattern_id"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        json_locations.sort_unstable();
        assert_eq!(json_locations, expected);
        let text = if staged { "index.rs" } else { "working.rs" };
        assert!(findings.iter().any(|item| {
            item["file"] == "fixture.rs" && item["content"] == format!("include!(\"{text}\");")
        }));

        let mut reader = csv::Reader::from_reader(csv.as_slice());
        let records = reader.records().collect::<Result<Vec<_>, _>>().unwrap();
        let mut csv_locations = records
            .iter()
            .map(|item| (&item[3], item[4].parse::<u64>().unwrap(), &item[0]))
            .collect::<Vec<_>>();
        csv_locations.sort_unstable();
        assert_eq!(csv_locations, expected);
        let patch = std::str::from_utf8(&patch).unwrap();
        let markdown = std::str::from_utf8(&markdown).unwrap();
        assert_eq!(
            markdown
                .lines()
                .filter(|line| line.starts_with("| `") && line.contains(".rs:"))
                .count(),
            expected.len()
        );
        assert_eq!(
            patch
                .lines()
                .filter(|line| line.starts_with("+// REMEDIATION"))
                .count(),
            findings
                .iter()
                .filter(|item| item["suggested_fix"].is_string())
                .count()
        );
        for &(file, line, _) in &expected {
            assert!(markdown.contains(&format!("| `{file}:{line}` |")));
        }
        if staged {
            git(root, &["apply", "--cached", "--check", "reports/out.patch"]);
        } else {
            git(root, &["apply", "--check", "reports/out.patch"]);
        }
    }

    assert_eq!(index(), original_index);
    assert_eq!(
        fs::read_to_string(root.join("fixture.rs")).unwrap(),
        working
    );
}

#[cfg(target_os = "linux")]
#[test]
fn baseline_tree_selection_avoids_version_only_expansion_and_bounds_unshielded_sources() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(root, &["config", "core.preloadindex", "false"]);
    git(root, &["config", "index.threads", "1"]);
    let commit = |message| {
        git(root, &["add", "--all"]);
        git(
            root,
            &[
                "-c",
                "user.name=Doctor",
                "-c",
                "user.email=doctor@example.invalid",
                "commit",
                "-qm",
                message,
            ],
        );
    };
    let nested = root.join(vec!["d".repeat(245); 9].join("/"));
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='root'\nversion='0.1.0'\n",
    )
    .unwrap();
    fs::write(
        nested.join("Cargo.toml"),
        "[package]\nname='nested'\nversion='0.1.0'\n",
    )
    .unwrap();
    for i in 0..15_000 {
        fs::write(nested.join(format!("file_{i:05}.rs")), "fn clean() {}\n").unwrap();
    }
    commit("wide manifest tree");
    // A full ls-tree response would exceed the per-command capture limit.
    // A version-only manifest edit does not require that listing.
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='root'\nversion='0.2.0'\n",
    )
    .unwrap();
    for args in [
        &["--changed", "--json"][..],
        &["--diff", "HEAD", "--only-new", "--strict", "--json"][..],
    ] {
        let result = doctor(root, args);
        assert!(result.status.success(), "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["scanned_files"], 0);
    }

    // Shrink the committed tree so the full Git response fits. Actual
    // dependency-context changes must enumerate it, but the unchanged
    // nested manifest shields every source from the enclosing edit.
    for i in 8000..15_000 {
        fs::remove_file(nested.join(format!("file_{i:05}.rs"))).unwrap();
    }
    commit("bounded manifest tree");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='root'\nversion='0.2.0'\n[dev-dependencies]\ntempfile='3'\n",
    )
    .unwrap();
    for args in [
        &["--changed", "--json"][..],
        &["--diff", "HEAD", "--only-new", "--strict", "--json"][..],
    ] {
        let shielded = doctor(root, args);
        assert!(shielded.status.success(), "{shielded:?}");
        let report: Value = serde_json::from_slice(&shielded.stdout).unwrap();
        assert_eq!(report["scanned_files"], 0);
    }

    fs::remove_file(nested.join("Cargo.toml")).unwrap();
    fs::write(root.join("report.csv"), "previous report\n").unwrap();
    // Once unshielded, retaining both current and previous records would
    // exceed the aggregate selection budget despite bounded raw Git output.
    let result = doctor(
        root,
        &[
            "--diff",
            "HEAD",
            "--only-new",
            "--strict",
            "--summary-only",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
        ],
    );
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("Git selection exceeds 33554432 byte budget"),
        "{result:?}"
    );
    assert_eq!(
        fs::read_to_string(root.join("report.csv")).unwrap(),
        "previous report\n"
    );
    assert!(!root.join("report.md").exists());
    let ranked = doctor(root, &["hotspots", "--changed", "--json"]);
    assert!(ranked.status.success(), "{ranked:?}");
    let report: Value = serde_json::from_slice(&ranked.stdout).unwrap();
    assert_eq!(report["selected_files"], 0);
}

#[cfg(target_os = "linux")]
#[test]
fn working_git_selection_budget_is_shared_by_tracked_untracked_and_baseline_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(root, &["config", "core.preloadindex", "false"]);
    git(root, &["config", "index.threads", "1"]);
    let nested = root.join(vec!["d".repeat(245); 9].join("/"));
    fs::create_dir_all(&nested).unwrap();
    for i in 0..8000 {
        fs::write(nested.join(format!("tracked_{i:05}.rs")), "fn clean() {}\n").unwrap();
    }
    git(root, &["add", "--all"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for i in 0..8000 {
        fs::write(
            nested.join(format!("tracked_{i:05}.rs")),
            "fn clean() {}\n\n",
        )
        .unwrap();
        fs::write(
            nested.join(format!("untracked_{i:05}.rs")),
            "fn clean() {}\n",
        )
        .unwrap();
    }
    // One Git response and its selected paths fit. Both responses together
    // exceed the selected-path budget, as do the old/current path pairs
    // for a baseline report on the tracked changes alone.
    let single = doctor(
        root,
        &["hotspots", "--diff", "HEAD", "--top", "1", "--json"],
    );
    assert!(single.status.success(), "{single:?}");
    let report: Value = serde_json::from_slice(&single.stdout).unwrap();
    assert_eq!(report["selected_files"], 8000);
    fs::write(root.join("report.csv"), "previous report\n").unwrap();
    for args in [
        &["hotspots", "--changed", "--json"][..],
        &[
            "--changed",
            "--summary-only",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
        ][..],
        &["--diff", "HEAD", "--only-new", "--strict", "--json"][..],
    ] {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Git selection exceeds 33554432 byte budget"),
            "{output:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("report.csv")).unwrap(),
        "previous report\n"
    );
    assert!(!root.join("report.md").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn staged_selection_budget_covers_index_targets_and_manifest_expansion() {
    use std::io::{BufWriter, Write};
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(root, &["config", "core.preloadindex", "false"]);
    git(root, &["config", "index.threads", "1"]);
    let commit = |message| {
        git(
            root,
            &[
                "-c",
                "user.name=Doctor",
                "-c",
                "user.email=doctor@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                message,
            ],
        );
    };
    commit("baseline");
    fs::write(root.join("blob"), "fn clean() {}\n").unwrap();
    let oid = command(root, "git", &["hash-object", "-w", "blob"]);
    assert!(oid.status.success(), "{oid:?}");
    let oid = std::str::from_utf8(&oid.stdout).unwrap().trim();
    let prefix = vec!["d".repeat(245); 9].join("/");
    let mut update = Command::new("git")
        .current_dir(root)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = BufWriter::new(update.stdin.take().unwrap());
    // An individual raw response fits under the Git capture cap. A
    // single-path selection admits these sources without twice owning paths.
    for i in 0..8000 {
        write!(input, "100644 {oid}\t{prefix}/file_{i:05}.rs\0").unwrap();
    }
    input.flush().unwrap();
    drop(input);
    assert!(update.wait().unwrap().success());

    fs::write(root.join("report.csv"), "previous report\n").unwrap();
    let assert_rejected = |args: &[&str]| {
        let result = doctor(root, args);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("Git staged selection exceeds 33554432 byte budget"),
            "{result:?}"
        );
        assert_eq!(
            fs::read_to_string(root.join("report.csv")).unwrap(),
            "previous report\n"
        );
        assert!(!root.join("report.md").exists());
    };
    let direct = doctor(root, &["hotspots", "--staged", "--top", "1", "--json"]);
    assert!(direct.status.success(), "{direct:?}");
    let report: Value = serde_json::from_slice(&direct.stdout).unwrap();
    assert_eq!(report["selected_files"], 8000);

    // Grow the index so the ls-files response fits the per-command cap
    // but eventual Target record slots and blobs exceed the selection cap.
    let mut update = Command::new("git")
        .current_dir(root)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = BufWriter::new(update.stdin.take().unwrap());
    for i in 8000..14600 {
        write!(input, "100644 {oid}\t{prefix}/file_{i:05}.rs\0").unwrap();
    }
    input.flush().unwrap();
    drop(input);
    assert!(update.wait().unwrap().success());

    // Commit the indexed sources below a nested Cargo.toml; the root
    // manifest change must not collect the shielded sources at all.
    let nested_manifest = format!("{prefix}/Cargo.toml");
    fs::write(
        root.join("manifest"),
        "[package]\nname='nested'\nversion='0.1.0'\n",
    )
    .unwrap();
    let manifest_oid = command(root, "git", &["hash-object", "-w", "manifest"]);
    assert!(manifest_oid.status.success(), "{manifest_oid:?}");
    let manifest_oid = std::str::from_utf8(&manifest_oid.stdout).unwrap().trim();
    git(
        root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "100644",
            manifest_oid,
            &nested_manifest,
        ],
    );
    commit("nested indexed sources");
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\ntempfile='3'\n",
    )
    .unwrap();
    git(root, &["add", "Cargo.toml"]);
    let shielded = doctor(root, &["--staged", "--json"]);
    assert!(shielded.status.success(), "{shielded:?}");
    let report: Value = serde_json::from_slice(&shielded.stdout).unwrap();
    assert_eq!(report["scanned_files"], 0);

    // Removing the shielding manifest expands the selection to all
    // sources; staged hotspots still ignores manifest-only changes.
    git(root, &["update-index", "--force-remove", &nested_manifest]);
    let hotspots = doctor(root, &["hotspots", "--staged", "--json"]);
    assert!(hotspots.status.success(), "{hotspots:?}");
    let report: Value = serde_json::from_slice(&hotspots.stdout).unwrap();
    assert_eq!(report["selected_files"], 0);
    assert_rejected(&[
        "--staged",
        "--summary-only",
        "--csv",
        "report.csv",
        "--markdown-report",
        "report.md",
    ]);
}

#[cfg(target_os = "linux")]
#[test]
fn staged_git_metadata_budget_rejects_large_index_output_before_report_writes() {
    use std::io::{BufWriter, Write};
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "baseline",
        ],
    );
    fs::write(root.join("blob"), "x").unwrap();
    let oid = command(root, "git", &["hash-object", "-w", "blob"]);
    assert!(oid.status.success(), "{oid:?}");
    let oid = std::str::from_utf8(&oid.stdout).unwrap().trim();
    let prefix = vec!["d".repeat(245); 10].join("/");
    let mut update = Command::new("git")
        .current_dir(root)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = BufWriter::new(update.stdin.take().unwrap());
    // Index-only non-Rust paths exercise actual Git metadata output, not
    // the source, manifest, or report-retention admission limits.
    for i in 0..14_000 {
        write!(input, "100644 {oid}\t{prefix}/doc_{i:05}.txt\0").unwrap();
    }
    input.flush().unwrap();
    drop(input);
    assert!(update.wait().unwrap().success());
    fs::write(root.join("report.csv"), "previous report\n").unwrap();
    let output = doctor(
        root,
        &[
            "--staged",
            "--summary-only",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("git stdout exceeds 33554432 byte limit")
    );
    assert_eq!(
        fs::read_to_string(root.join("report.csv")).unwrap(),
        "previous report\n"
    );
    assert!(!root.join("report.md").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn git_root_capture_failure_is_not_treated_as_a_non_git_directory() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let git = bin.join("git");
    fs::write(&git, "#!/bin/sh\nexec head -c 1048577 /dev/zero >&2\n").unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rustok-doctor"))
        .current_dir(root)
        .env("PATH", path)
        .args(["--path", ".", "--json", "--markdown-report", "report.md"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("git stderr exceeds 1048576 byte limit")
    );
    assert!(!root.join("report.md").exists());
}

#[test]
fn git_selectors_reject_unmerged_rust_and_manifests_even_with_clean_working_content() {
    for (name, base, ours, theirs) in [
        (
            "source.rs",
            "fn base() {}\n",
            "fn ours() {}\n",
            "fn theirs() {}\n",
        ),
        (
            "Cargo.toml",
            "[dependencies]\nhelper = '1'\n",
            "[dependencies]\nhelper = '2'\n",
            "[dependencies]\nhelper = '3'\n",
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main", "--template="]);
        git(root, &["config", "user.name", "Doctor Test"]);
        git(root, &["config", "user.email", "doctor@example.invalid"]);
        fs::write(root.join(name), base).unwrap();
        git(root, &["add", "--", name]);
        git(root, &["commit", "-qm", "base"]);
        git(root, &["checkout", "-qb", "other"]);
        fs::write(root.join(name), theirs).unwrap();
        git(root, &["commit", "-qam", "theirs"]);
        git(root, &["checkout", "-q", "main"]);
        fs::write(root.join(name), ours).unwrap();
        git(root, &["commit", "-qam", "ours"]);
        let merge = command(root, "git", &["merge", "--no-edit", "other"]);
        assert!(!merge.status.success(), "{merge:?}");
        let conflicts = command(root, "git", &["ls-files", "--unmerged"]);
        assert!(conflicts.status.success(), "{conflicts:?}");
        assert!(!conflicts.stdout.is_empty());

        // Removing conflict markers does not resolve index stages.
        fs::write(root.join(name), ours).unwrap();
        for selector in [
            &["--staged"][..],
            &["--changed"],
            &["--diff", "HEAD"],
            &["--changed", "--only-new"],
            &["--diff", "HEAD", "--only-new"],
        ] {
            let args = [selector, &["--strict", "--json", "--csv", "out.csv"]].concat();
            let output = doctor(root, &args);
            assert_eq!(output.status.code(), Some(2), "{name} {args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains("Unmerged") && stderr.contains(name),
                "{stderr}"
            );
            assert!(output.stdout.is_empty());
            assert!(!root.join("out.csv").exists());
        }

        let hotspots = doctor(root, &["hotspots", "--changed", "--json"]);
        assert_eq!(hotspots.status.code(), Some(2), "{hotspots:?}");

        git(root, &["add", "--", name]);
        let output = doctor(root, &["--changed", "--only-new", "--strict", "--json"]);
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn only_new_filters_shifted_findings_and_reports_added_occurrences() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(root.join("tracked.rs"), "include!(\"existing.rs\");\n").unwrap();
    git(root, &["add", "--", "tracked.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    fs::write(
        root.join("tracked.rs"),
        "\n// Moved down\ninclude!(\"existing.rs\");\n",
    )
    .unwrap();
    fs::write(root.join("new.rs"), "include!(\"untracked.rs\");\n").unwrap();

    let diff = doctor(
        root,
        &[
            "hygiene",
            "--diff",
            "HEAD",
            "--only-new",
            "--strict",
            "--json",
        ],
    );
    assert!(diff.status.success(), "{diff:?}");
    let report: Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert_eq!(report["scanned_files"], 1);
    assert_eq!(report["baseline"]["existing_findings"], 1);
    assert_eq!(report["total_findings"], 0);

    fs::write(
        root.join("tracked.rs"),
        "\ninclude!(\"existing.rs\");\ninclude!(\"existing.rs\");\n",
    )
    .unwrap();
    let changed = doctor(
        root,
        &[
            "hygiene",
            "--changed",
            "--only-new",
            "--strict",
            "--json",
            "--patch",
            "doctor.patch",
        ],
    );
    assert_eq!(changed.status.code(), Some(1), "{changed:?}");
    let report: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(report["baseline"]["existing_findings"], 1);
    assert_eq!(report["total_findings"], 2);
    assert_eq!(report["findings"][0]["file"], "new.rs");
    assert_eq!(report["findings"][1]["file"], "tracked.rs");
    let patch = fs::read_to_string(root.join("doctor.patch")).unwrap();
    assert_eq!(patch.matches("REMEDIATION (P-ZERO-INCLUDE").count(), 2);
    git(root, &["apply", "--check", "doctor.patch"]);
}

#[test]
fn rule_filter_constrains_report_and_baseline_counts() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let first = "include!(\"old.rs\");\nfn first(s: &str) -> bool { s.chars().count() > 5 }\n";
    fs::write(root.join("lib.rs"), first).unwrap();
    git(root, &["add", "--", "lib.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    fs::write(
        root.join("lib.rs"),
        format!(
            "{first}include!(\"new.rs\");\nfn second(s: &str) -> bool {{ s.chars().count() > 10 }}\n"
        ),
    )
    .unwrap();
    let run = |selection: &[&str]| {
        let mut args = vec!["hygiene", "--changed", "--only-new", "--json"];
        args.extend_from_slice(selection);
        let output = doctor(root, &args);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let default = run(&[]);
    assert_eq!(default["total_findings"], 2);
    assert_eq!(default["baseline"]["existing_findings"], 2);
    assert!(default.get("rule_filter").is_none());

    let only = run(&["--rule", "P-RUST-CHAR-COUNT-FOR-LIMIT"]);
    assert_eq!(only["total_findings"], 1);
    assert_eq!(only["baseline"]["existing_findings"], 1);
    assert_eq!(only["scope"], "code_quality");
    assert_eq!(only["rule_filter"], json!(["P-RUST-CHAR-COUNT-FOR-LIMIT"]));
    assert_eq!(
        only["findings"][0]["pattern_id"],
        "P-RUST-CHAR-COUNT-FOR-LIMIT"
    );
    assert_eq!(only["findings"][0]["line"], 4);

    let multi = run(&[
        "--rule",
        "P-ZERO-INCLUDE, P-RUST-CHAR-COUNT-FOR-LIMIT, P-ZERO-INCLUDE",
    ]);
    assert_eq!(
        multi["rule_filter"],
        json!(["P-RUST-CHAR-COUNT-FOR-LIMIT", "P-ZERO-INCLUDE"])
    );
    assert_eq!(multi["findings"], default["findings"]);
}

#[test]
fn compiler_rule_filter_requires_a_capture_instead_of_reporting_zero() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let file = Path::new("probe.rs");
    let source = "include!(\"old.rs\");";
    fs::write(root.join(file), source).unwrap();
    let compiler = "P-MAP-ERR-STRING-CONVERSION-MISMATCH";
    let clippy = "P-RUST-EAGER-FALLBACK-ALLOCATION";
    let native = "P-ZERO-INCLUDE";
    let mixed = format!("{native},{clippy},{compiler}");
    for (selector, ids) in [
        (compiler, compiler.to_owned()),
        (clippy, clippy.to_owned()),
        (mixed.as_str(), format!("{compiler}, {clippy}")),
    ] {
        let output = doctor(
            root,
            &[
                "hygiene", "--path", "probe.rs", "--rule", selector, "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!(
                "--rule {ids}: compiler rules require --cargo-diagnostics FILE"
            )),
            "{output:?}"
        );
    }
    for selection in [&["--staged"][..], &["--changed", "--only-new"][..]] {
        let mut args = vec!["hygiene", "--rule", compiler];
        args.extend_from_slice(selection);
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("compiler rules cannot be selected with --staged or --only-new"),
            "{output:?}"
        );
    }

    let native_scan = doctor(
        root,
        &["hygiene", "--path", "probe.rs", "--rule", native, "--json"],
    );
    assert!(native_scan.status.success(), "{native_scan:?}");
    let native_scan: Value = serde_json::from_slice(&native_scan.stdout).unwrap();
    assert_eq!(native_scan["total_findings"], 1);

    write_cargo_capture(&root.join("cargo.jsonl"), &[], Some(true));
    let imported = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "probe.rs",
            "--rule",
            &mixed,
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert!(imported.status.success(), "{imported:?}");
    let imported: Value = serde_json::from_slice(&imported.stdout).unwrap();
    assert_eq!(imported["cargo_diagnostics"]["build_succeeded"], true);
    assert_eq!(imported["findings"], native_scan["findings"]);
    assert_eq!(imported["rule_filter"], json!([compiler, clippy, native]));
}

#[test]
fn rule_filter_requires_executable_ids_and_cannot_narrow_gates() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("lib.rs"),
        "include!(\"old.rs\");\nfn f(v: i32) {\n    validate(v);\n}\n",
    )
    .unwrap();
    for (args, reason) in [
        (
            &["--rule", "P-NOT-A-REAL-RULE"][..],
            "no executable Doctor rule",
        ),
        (
            &["--rule", "P-ZERO-INCLUDE,"][..],
            "comma-separated pattern IDs",
        ),
        (
            &["--rule", "P-RUST-IGNORED-VALIDATION-RESULT"][..],
            "requires --include-contract-review",
        ),
        (
            &["--rule", "P-ZERO-INCLUDE", "--strict"][..],
            "focused reports",
        ),
        (
            &["--rule", "P-ZERO-INCLUDE", "--fail-on", "P1"][..],
            "focused reports",
        ),
        (
            &["--rule", "P-ZERO-INCLUDE", "--patch", "doctor.patch"][..],
            "focused reports",
        ),
        (
            &["--rule", "P-ZERO-INCLUDE", "--github-annotations"][..],
            "focused reports",
        ),
        (
            &[
                "--rule",
                "P-ZERO-INCLUDE",
                "--ignore-rule",
                "P-ZERO-INCLUDE",
            ][..],
            "mutually exclusive",
        ),
        (
            &["hotspots", "--rule", "P-ZERO-INCLUDE"][..],
            "hotspots accepts",
        ),
    ] {
        let mut command = vec!["--path", "lib.rs"];
        command.extend_from_slice(args);
        let output = doctor(root, &command);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    }
    assert!(!root.join("doctor.patch").exists());

    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "lib.rs",
            "--rule",
            "P-RUST-IGNORED-VALIDATION-RESULT",
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "including_contract_review");
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-RUST-IGNORED-VALIDATION-RESULT"
    );
}

#[test]
fn include_baseline_matches_the_invocation_not_its_neighbors() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let path = root.join("source.rs");
    let existing = r#"include!("existing.rs");"#;
    let added = r#"include!("added.rs");"#;
    fs::write(&path, format!("{existing}\n")).unwrap();
    git(root, &["add", "--", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for (source, previous, new) in [
        (format!("{existing} fn helper() {{}}\n"), 1, None),
        (format!("{existing} {added}\n"), 1, Some(added)),
        (format!("{existing} {existing}\n"), 1, Some(existing)),
        (format!("{added}\n"), 0, Some(added)),
    ] {
        fs::write(&path, &source).unwrap();
        for selector in [&["--changed"][..], &["--diff", "HEAD"][..]] {
            let args = [
                selector,
                &["--only-new", "--strict", "--json", "--patch", "notes.patch"],
            ]
            .concat();
            let output = doctor(root, &args);
            let count = usize::from(new.is_some());
            assert_eq!(output.status.code(), Some(count as i32), "{output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["baseline"]["existing_findings"], previous);
            assert_eq!(report["total_findings"], count);
            assert_eq!(report["ast_parse_failures"], json!([]));
            let patch = fs::read_to_string(root.join("notes.patch")).unwrap();
            assert_eq!(patch.matches("+// REMEDIATION").count(), count);
            if let Some(new) = new {
                let finding = &report["findings"][0];
                assert_eq!(finding["pattern_id"], "P-ZERO-INCLUDE");
                assert!(
                    finding["message"]
                        .as_str()
                        .unwrap()
                        .contains(new.trim_end_matches(';'))
                );
                git(root, &["apply", "--check", "notes.patch"]);
            }
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
}

#[test]
fn baseline_skips_unused_history_without_losing_untracked_predecessors() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = '1'\n",
    )
    .unwrap();
    fs::write(root.join("old.rs"), "include!(\"legacy.rs\");\n").unwrap();
    fs::write(root.join("README.md"), "# Baseline\n").unwrap();
    git(root, &["add", "--", "Cargo.toml", "old.rs", "README.md"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    let head = command(root, "git", &["rev-parse", "HEAD"]);
    assert!(head.status.success(), "{head:?}");
    let head = String::from_utf8(head.stdout).unwrap();
    let run = |selector: &[&str], code| {
        let args = [selector, &["--only-new", "--strict", "--json"]].concat();
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(code), "{selector:?}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ast_parse_failures"], json!([]));
        assert_eq!(report["baseline"]["commit"], head.trim());
        report
    };

    let selectors = [&["--diff", "HEAD"][..], &["--changed"][..]];
    fs::write(root.join("README.md"), "# Updated docs\n").unwrap();
    for selector in selectors {
        let report = run(selector, 0);
        assert_eq!(report["scanned_files"], 0);
        assert_eq!(report["total_findings"], 0);
        assert_eq!(report["baseline"]["existing_findings"], 0);
    }

    fs::write(root.join("added.rs"), "use helper::Fixture;\n").unwrap();
    git(root, &["add", "--", "added.rs"]);
    for selector in selectors {
        let report = run(selector, 1);
        assert_eq!(report["scanned_files"], 1);
        assert_eq!(report["total_findings"], 1);
        assert_eq!(report["baseline"]["existing_findings"], 0);
        assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
        assert_eq!(report["findings"][0]["file"], "added.rs");
    }

    git(root, &["rm", "--cached", "--", "old.rs"]);
    let diff = run(&["--diff", "HEAD"], 1);
    assert_eq!(diff["scanned_files"], 1);
    assert_eq!(diff["baseline"]["existing_findings"], 0);
    let changed = run(&["--changed"], 1);
    assert_eq!(changed["scanned_files"], 2);
    assert_eq!(changed["baseline"]["existing_findings"], 1);
    assert_eq!(changed["findings"], diff["findings"]);
}

#[test]
fn baseline_ignores_gitlinks_named_like_rust_sources_or_manifests() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(root, &["config", "user.name", "Doctor Test"]);
    git(root, &["config", "user.email", "doctor@example.invalid"]);
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("Cargo.toml"), "[dependencies]\nhelper = '1'\n").unwrap();
    fs::write(root.join("nested/lib.rs"), "use helper::Thing;\n").unwrap();
    git(root, &["add", "--all"]);
    git(root, &["commit", "-qm", "seed"]);
    let revision = command(root, "git", &["rev-parse", "HEAD"]);
    assert!(revision.status.success(), "{revision:?}");
    let oid = String::from_utf8(revision.stdout).unwrap();
    for path in ["vendor.rs", "nested/Cargo.toml"] {
        let entry = format!("160000,{},{}", oid.trim(), path);
        git(root, &["update-index", "--add", "--cacheinfo", &entry]);
    }
    git(root, &["commit", "-qm", "gitlinks"]);

    // A manifest-only change requires full-tree expansion. A gitlink is
    // neither a source nor a nested manifest boundary.
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = '1'\n",
    )
    .unwrap();
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 1);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["file"], "nested/lib.rs");
    assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");

    // A regular source replacing a gitlink has no old Rust blob.
    git(root, &["checkout", "--", "Cargo.toml"]);
    fs::write(root.join("vendor.rs"), "include!(\"new.rs\");\n").unwrap();
    git(root, &["add", "--", "vendor.rs"]);
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], 1);
    assert_eq!(report["baseline"]["existing_findings"], 0);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["file"], "vendor.rs");
}

#[test]
fn targeted_baseline_uses_the_old_manifest_for_literal_renamed_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let old = "nested [旧]/src/old file.rs";
    let new = "src/new file.rs";
    fs::create_dir_all(root.join("nested [旧]/src")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = '1'\n",
    )
    .unwrap();
    fs::write(
        root.join("nested [旧]/Cargo.toml"),
        "[dependencies]\nhelper = '1'\n",
    )
    .unwrap();
    fs::write(
        root.join(old),
        "include!(\"legacy.rs\");\nuse helper::Fixture;\n",
    )
    .unwrap();
    git(root, &["add", "--all"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    git(root, &["mv", "--", old, new]);
    for selector in [&["--diff", "HEAD"][..], &["--changed"][..]] {
        let args = [selector, &["--only-new", "--strict", "--json"]].concat();
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scanned_files"], 1);
        assert_eq!(report["baseline"]["existing_findings"], 1);
        assert_eq!(report["ast_parse_failures"], json!([]));
        assert_eq!(report["total_findings"], 1);
        assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
        assert_eq!(report["findings"][0]["file"], new);
    }
}

#[test]
fn only_new_follows_renames_and_uses_the_base_manifest() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("Cargo.toml"), "[dependencies]\nhelper = \"1\"\n").unwrap();
    let source = "include!(\"existing.rs\");\nuse helper::Fixture;\n";
    fs::write(root.join("src/old file.rs"), source).unwrap();
    git(root, &["add", "--", "Cargo.toml", "src"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    git(root, &["mv", "src/old file.rs", "src/new file.rs"]);
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = \"1\"\n",
    )
    .unwrap();
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["baseline"]["existing_findings"], 1);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
    assert_eq!(report["findings"][0]["file"], "src/new file.rs");

    git(root, &["mv", "src/new file.rs", "src/old file.rs"]);
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["baseline"]["existing_findings"], 1);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
    assert_eq!(report["findings"][0]["file"], "src/old file.rs");
}

#[test]
fn manifest_only_baseline_stops_at_unchanged_nested_crates() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let regular = "[dependencies]\nhelper = '1'\n";
    let dev = "[dev-dependencies]\nhelper = '1'\n";
    let affected = [
        "owner",
        "owner/added",
        "owner/removed",
        "owner/shield/changed",
    ];
    for path in affected {
        let path = root.join(path);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(path.join("src/lib.rs"), "use helper::Thing;\n").unwrap();
        if !path.ends_with("added") {
            fs::write(path.join("Cargo.toml"), regular).unwrap();
        }
    }
    fs::create_dir_all(root.join("owner/shield/src")).unwrap();
    fs::write(root.join("owner/shield/Cargo.toml"), regular).unwrap();
    fs::write(root.join("owner/shield/src/legacy.rs"), "fn incomplete(").unwrap();
    git(root, &["add", "--", "owner"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for path in ["owner", "owner/added", "owner/shield/changed"] {
        fs::write(root.join(path).join("Cargo.toml"), dev).unwrap();
    }
    git(root, &["add", "--", "owner/added/Cargo.toml"]);
    fs::remove_file(root.join("owner/removed/Cargo.toml")).unwrap();

    for flags in [
        &["--diff", "HEAD", "--only-new"][..],
        &["--changed", "--only-new"],
        &["--diff", "HEAD"],
        &["--changed"],
    ] {
        let args = [flags, &["--strict", "--json"]].concat();
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scanned_files"], affected.len());
        assert_eq!(report["ast_parse_failures"], json!([]));
        assert_eq!(report["total_findings"], affected.len());
        let mut files = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| {
                assert_eq!(finding["pattern_id"], "P-DEV-DEP-PROD-LEAK");
                finding["file"].as_str().unwrap().to_owned()
            })
            .collect::<Vec<_>>();
        let mut expected = affected.map(|dir| format!("{dir}/src/lib.rs"));
        files.sort();
        expected.sort();
        assert_eq!(files, expected);
    }

    // A changed source is selected independently of the manifest-only expansion.
    fs::write(root.join("owner/shield/src/legacy.rs"), "fn now_valid() {}").unwrap();
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scanned_files"], affected.len() + 1);
    let failures = report["ast_parse_failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0]["file"], "owner/shield/src/legacy.rs");
    assert_eq!(failures[0]["baseline"], true);
    let current = doctor(root, &["--diff", "HEAD", "--strict", "--json"]);
    assert_eq!(current.status.code(), Some(1), "{current:?}");
    let report: Value = serde_json::from_slice(&current.stdout).unwrap();
    assert_eq!(report["scanned_files"], affected.len() + 1);
    assert_eq!(report["ast_parse_failures"], json!([]));
}

#[test]
fn current_diff_manifest_only_review_handles_repair_and_version_only_changes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let manifest = root.join("Cargo.toml");
    let regular = "[dependencies]\nhelper = '1'\n";
    fs::write(root.join("lib.rs"), "use helper::Thing;\n").unwrap();
    fs::write(&manifest, [0xff]).unwrap();
    let commit = |message| {
        git(root, &["add", "--all"]);
        git(
            root,
            &[
                "-c",
                "user.name=Doctor Test",
                "-c",
                "user.email=doctor@example.invalid",
                "commit",
                "-qm",
                message,
            ],
        );
    };
    commit("broken manifest");
    let current_selectors = [&["--changed"][..], &["--diff", "HEAD"]];
    let check = |code, files| {
        for flags in current_selectors {
            let output = doctor(root, &[flags, &["--strict", "--json"]].concat());
            assert_eq!(output.status.code(), Some(code), "{output:?}");
            if code == 2 {
                assert!(output.stdout.is_empty());
                assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo.toml"));
            } else {
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(report["scanned_files"], files);
                assert_eq!(report["total_findings"], 0);
                assert!(report.get("baseline").is_none_or(Value::is_null));
            }
        }
    };
    fs::write(&manifest, regular).unwrap();
    check(0, 1);
    let comparison = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(comparison.status.code(), Some(2), "{comparison:?}");
    commit("repaired manifest");

    fs::write(&manifest, "[dependencies]\nhelper = '2'\n").unwrap();
    check(0, 0);
    fs::write(&manifest, [0xff]).unwrap();
    check(2, 0);
    for flags in current_selectors {
        let output = doctor(root, &[&["hotspots"][..], flags, &["--json"]].concat());
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["selected_files"], 0);
    }
}

#[test]
fn manifest_only_baseline_skips_removed_directories_replaced_with_files() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let regular = "[dependencies]\nhelper = '1'\n";
    for path in ["owner/src", "owner/retired/src", "owner/folded"] {
        fs::create_dir_all(root.join(path)).unwrap();
        fs::write(root.join(path).join("lib.rs"), "use helper::Thing;\n").unwrap();
    }
    for path in ["owner", "owner/retired"] {
        fs::write(root.join(path).join("Cargo.toml"), regular).unwrap();
    }

    let commit = |message| {
        git(
            root,
            &[
                "-c",
                "user.name=Doctor Test",
                "-c",
                "user.email=doctor@example.invalid",
                "commit",
                "-qm",
                message,
            ],
        );
    };
    git(root, &["add", "--", "owner"]);
    commit("baseline");

    for path in ["owner/retired", "owner/folded"] {
        fs::remove_dir_all(root.join(path)).unwrap();
        fs::write(root.join(path), "retired scope\n").unwrap();
    }
    fs::write(
        root.join("owner/Cargo.toml"),
        "[dev-dependencies]\nhelper = '1'\n",
    )
    .unwrap();

    let assert_report = |selector: &[&str]| {
        let args = [selector, &["--only-new", "--strict", "--json"]].concat();
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scanned_files"], 1);
        assert_eq!(report["ast_parse_failures"], json!([]));
        assert_eq!(report["total_findings"], 1);
        assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
        assert_eq!(report["findings"][0]["file"], "owner/src/lib.rs");
    };
    assert_report(&["--changed"]);
    assert_report(&["--diff", "HEAD"]);
    git(root, &["add", "--all", "--", "owner"]);
    assert_report(&["--changed"]);
    assert_report(&["--diff", "HEAD"]);
    commit("replace retired directories with plain files");
    assert_report(&["--diff", "HEAD^"]);
}

#[test]
fn manifest_only_gate_does_not_confuse_a_local_module_with_a_dev_dependency() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let manifest = root.join("Cargo.toml");
    let source = root.join("source.rs");
    let local =
        "mod helper { pub struct Local; }\npub fn local() { let _ = crate::helper::Local; }\n";
    fs::write(&manifest, "[dependencies]\nhelper = '1'\n").unwrap();
    fs::write(&source, local).unwrap();
    git(root, &["add", "--", "source.rs", "Cargo.toml"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    fs::write(&manifest, "[dev-dependencies]\nhelper = '1'\n").unwrap();

    let run = || {
        doctor(
            root,
            &["--diff", "HEAD", "--only-new", "--strict", "--json"],
        )
    };
    let local_import = run();
    assert_eq!(local_import.status.code(), Some(0), "{local_import:?}");
    let report: Value = serde_json::from_slice(&local_import.stdout).unwrap();
    assert_eq!(report["scanned_files"], 1);
    assert_eq!(report["total_findings"], 0);
    assert_eq!(report["ast_parse_failures"], json!([]));

    fs::write(&source, format!("{local}use ::helper::Remote;\n")).unwrap();
    let external_import = run();
    assert_eq!(
        external_import.status.code(),
        Some(1),
        "{external_import:?}"
    );
    let report: Value = serde_json::from_slice(&external_import.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
    assert_eq!(report["findings"][0]["line"], 3);
}

#[test]
fn strict_dev_dependency_gate_distinguishes_grouped_imports_from_nested_modules() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Cargo.toml"),
        "[dev-dependencies]\nhelper = '1'\n",
    )
    .unwrap();
    let source = root.join("source.rs");
    let local = "mod local { pub mod helper { pub struct Local; } }\nuse crate::local::{\n    helper::Local,\n};\n";
    let run = || doctor(root, &["--path", "source.rs", "--strict", "--json"]);
    fs::write(&source, local).unwrap();
    let accepted = run();
    assert_eq!(accepted.status.code(), Some(0), "{accepted:?}");
    let report: Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    assert_eq!(report["ast_parse_failures"], json!([]));

    fs::write(
        &source,
        format!("{local}use {{\n    helper as genuine,\n}};\n"),
    )
    .unwrap();
    let rejected = run();
    assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
    let report: Value = serde_json::from_slice(&rejected.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], "P-DEV-DEP-PROD-LEAK");
    assert_eq!(report["findings"][0]["line"], 6);
}

#[test]
fn only_new_preserves_distinct_dependency_causes_on_unchanged_or_renamed_lines() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    for owner in ["first", "second"] {
        fs::create_dir_all(root.join(owner).join("src")).unwrap();
    }
    let alpha_dev = "[dependencies]\nbeta = '1'\n[dev-dependencies]\nalpha = '1'\n";
    let beta_dev = "[dependencies]\nalpha = '1'\n[dev-dependencies]\nbeta = '1'\n";
    let both_dev = "[dev-dependencies]\nalpha = '1'\nbeta = '1'\n";
    let manifest = root.join("first/Cargo.toml");
    fs::write(&manifest, alpha_dev).unwrap();
    fs::write(root.join("second/Cargo.toml"), beta_dev).unwrap();
    fs::write(
        root.join("first/src/lib.rs"),
        "use alpha::A; use beta::B;\ninclude!(\"existing.rs\");\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );

    let check = |expected_existing, expected_file: &str| {
        let output = doctor(
            root,
            &["--diff", "HEAD", "--only-new", "--strict", "--json"],
        );
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["baseline"]["existing_findings"], expected_existing);
        assert_eq!(report["total_findings"], 1);
        let finding = &report["findings"][0];
        assert_eq!(finding["pattern_id"], "P-DEV-DEP-PROD-LEAK");
        assert_eq!(finding["file"], expected_file);
        assert!(finding["message"].as_str().unwrap().contains("'beta'"));
    };

    // A different cause on the same line must not match the old finding.
    fs::write(&manifest, beta_dev).unwrap();
    check(1, "first/src/lib.rs");

    // Both causes must be emitted, even when the first one already existed.
    fs::write(&manifest, both_dev).unwrap();
    check(2, "first/src/lib.rs");

    // Moving unchanged source to a crate with another manifest changes the cause.
    fs::write(&manifest, alpha_dev).unwrap();
    git(root, &["mv", "first/src/lib.rs", "second/src/lib.rs"]);
    check(1, "second/src/lib.rs");
}

#[test]
fn only_new_requires_a_git_base_and_rejects_unpaired_compiler_diagnostics() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    for (args, expected) in [
        (
            vec!["hygiene", "--only-new"],
            "requires hygiene or security with --diff REF or --changed",
        ),
        (
            vec!["hotspots", "--changed", "--only-new"],
            "requires hygiene or security with --diff REF or --changed",
        ),
        (
            vec![
                "hygiene",
                "--changed",
                "--only-new",
                "--cargo-diagnostics",
                "capture.jsonl",
            ],
            "has no baseline capture",
        ),
        (
            vec!["hygiene", "--diff", "bad-ref", "--only-new"],
            "rev-parse",
        ),
    ] {
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
}

#[test]
fn parallel_claims_keep_original_order_even_with_a_higher_index_error() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // The first selected target must be scanned before the stale span
    // fails; the later invalid UTF-8 target can fail immediately.
    let mut first = (0..4096)
        .map(|index| format!("fn f{index}() {{}}\n"))
        .collect::<String>();
    // Also exercise the heavy AST lane's result/error handoff.
    first.push_str("//");
    first.push_str(&"x".repeat(300_000));
    fs::write(root.join("a-first.rs"), &first).unwrap();
    fs::write(root.join("b-second.rs"), [0xff, 0xfe]).unwrap();
    for i in 0..24 {
        fs::write(root.join(format!("z-clean-{i}.rs")), "fn clean() {}").unwrap();
    }
    let capture = root.join("cargo.jsonl");
    write_cargo_capture(
        &capture,
        &[compiler_message(
            "let_underscore_lock",
            Path::new("a-first.rs"),
            1,
            1,
            "fn stale() {}",
        )],
        Some(true),
    );
    let mut expected = None;
    for threads in ["1", "4", "5000"] {
        let output = doctor(
            root,
            &[
                "--path",
                ".",
                "--cargo-diagnostics",
                "cargo.jsonl",
                "--threads",
                threads,
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("a-first.rs:1: let_underscore_lock diagnostic span does not match"),
            "{error}"
        );
        if let Some(expected) = &expected {
            assert_eq!(&error, expected);
        } else {
            expected = Some(error);
        }
    }
}

#[test]
fn parallel_dynamic_claims_preserve_reports_for_skewed_work_and_worker_cap() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // Heavy files deliberately cluster at the beginning of path order;
    // the exact finding/report order may not depend on worker completion.
    for index in 0..8 {
        let heavy = format!(
            "include!(\"local.rs\");\n{}",
            (0..256)
                .map(|i| format!("fn check_{i}() {{}}\n"))
                .collect::<String>()
        );
        fs::write(root.join(format!("a-heavy-{index}.rs")), heavy).unwrap();
    }
    for index in 0..40 {
        fs::write(
            root.join(format!("z-small-{index}.rs")),
            "include!(\"small.rs\");",
        )
        .unwrap();
    }
    let serial = doctor(root, &["--path", ".", "--threads", "1", "--json"]);
    assert!(serial.status.success(), "{serial:?}");
    for threads in ["4", "5000"] {
        let output = doctor(root, &["--path", ".", "--threads", threads, "--json"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(serial.stdout, output.stdout);
    }
    let report: Value = serde_json::from_slice(&serial.stdout).unwrap();
    assert_eq!(report["scanned_files"], 48);
    assert_eq!(report["total_findings"], 48);
}

#[test]
fn weighted_admission_preserves_heavy_index_and_baseline_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let large = format!("//{}\ninclude!(\"legacy.rs\");\n", "x".repeat(430_918));
    let exclusive = format!("//{}\ninclude!(\"legacy.rs\");\n", "x".repeat(600_000));
    for index in 0..4 {
        fs::write(
            root.join(format!("a-heavy-{index}.rs")),
            if index == 0 { &exclusive } else { &large },
        )
        .unwrap();
    }
    for index in 0..24 {
        fs::write(root.join(format!("z-small-{index}.rs")), "fn clean() {}\n").unwrap();
    }
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for index in 0..4 {
        let path = root.join(format!("a-heavy-{index}.rs"));
        let previous = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{previous}include!(\"new.rs\");\n")).unwrap();
    }
    for index in 0..24 {
        fs::write(
            root.join(format!("z-small-{index}.rs")),
            "include!(\"new.rs\");\n",
        )
        .unwrap();
    }
    git(root, &["add", "."]);
    for selector in [&["--staged"][..], &["--diff", "HEAD", "--only-new"][..]] {
        let run = |threads| {
            let args = [selector, &["--strict", "--threads", threads, "--json"]].concat();
            let output = doctor(root, &args);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            output.stdout
        };
        let serial = run("1");
        assert_eq!(serial, run("4"));
        assert_eq!(serial, run("32"));
        let report: Value = serde_json::from_slice(&serial).unwrap();
        assert_eq!(report["scanned_files"], 28);
        assert_eq!(report["ast_parse_failures"], serde_json::json!([]));
        assert_eq!(
            report["total_findings"],
            if selector[0] == "--staged" { 32 } else { 28 }
        );
    }
}

#[test]
fn parallel_scan_keeps_findings_in_file_order() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for number in 0..24 {
        fs::write(
            root.join(format!("file-{number:02}.rs")),
            b"include!(\"child.rs\");\n",
        )
        .unwrap();
    }
    fs::write(
        root.join("file-08.rs"),
        "include!(\"child.rs\");\nfn broken(",
    )
    .unwrap();
    let serial = doctor(root, &["--path", ".", "--threads", "1", "--json"]);
    let parallel = doctor(root, &["--path", ".", "--threads", "4", "--json"]);
    assert!(
        serial.status.success(),
        "{}",
        String::from_utf8_lossy(&serial.stderr)
    );
    assert!(
        parallel.status.success(),
        "{}",
        String::from_utf8_lossy(&parallel.stderr)
    );
    let serial: Value = serde_json::from_slice(&serial.stdout).unwrap();
    let parallel: Value = serde_json::from_slice(&parallel.stdout).unwrap();
    assert_eq!(serial, parallel);
    assert_eq!(serial["ast_parse_failures"].as_array().unwrap().len(), 1);
    assert_eq!(serial["ast_parse_failures"][0]["file"], "file-08.rs");
}

#[test]
fn crate_selection_uses_package_names_and_rejects_non_packages() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = ['crates/modules/rustok-shop/ports', 'xtask']\n",
    )
    .unwrap();
    for (path, name) in [
        ("crates/modules/rustok-shop/ports", "rustok-shop-ports"),
        ("xtask", "xtask"),
    ] {
        let package = root.join(path);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.1.0'\n"),
        )
        .unwrap();
        fs::write(package.join("src/lib.rs"), "fn run() {}\n").unwrap();
    }
    fs::create_dir_all(root.join("apps/next-frontend/src")).unwrap();
    let output = doctor(
        root,
        &[
            "hotspots",
            "--crate",
            "shop-ports,xtask,rustok-shop-ports",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 2);
    assert_eq!(
        report["files"][0]["file"],
        "crates/modules/rustok-shop/ports/src/lib.rs"
    );
    assert_eq!(report["files"][1]["file"], "xtask/src/lib.rs");
    for name in ["next-frontend", "..", "shop-ports,", "xtask,missing"] {
        let output = doctor(root, &["--crate", name, "--json"]);
        assert_eq!(output.status.code(), Some(2), "{name}");
    }
}

#[test]
fn standalone_crate_inventory_preserves_directory_and_manifest_selection() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for (path, name) in [
        ("crates/utils/long-package-directory", "rustok-first"),
        ("apps/x", "rustok-second"),
    ] {
        let package = root.join(path);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.1.0'\n"),
        )
        .unwrap();
        fs::write(package.join("src/lib.rs"), "fn run() {}\n").unwrap();
    }
    fs::write(root.join("crates/utils/not-a-directory"), "ignored").unwrap();
    fs::create_dir_all(root.join("apps/no-manifest")).unwrap();
    fs::create_dir_all(root.join("apps/not-a-package")).unwrap();
    fs::write(root.join("apps/not-a-package/Cargo.toml"), "[workspace]\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        root.join("crates/utils/long-package-directory"),
        root.join("apps/link"),
    )
    .unwrap();

    let output = doctor(root, &["hotspots", "--crate", "first,second", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 2);
    assert_eq!(report["files"][0]["file"], "apps/x/src/lib.rs");
    assert_eq!(
        report["files"][1]["file"],
        "crates/utils/long-package-directory/src/lib.rs"
    );
    let output = doctor(root, &["--crate", "not-a-package", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
}

#[test]
fn ambiguous_crate_selection_reports_only_ten_examples() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for index in 0..12 {
        let package = root.join(format!("crates/modules/candidate-{index:02}"));
        fs::create_dir_all(package.join("src")).unwrap();
        let name = if index == 11 {
            "rustok-example".to_owned()
        } else {
            format!("rustok-example-{index:02}")
        };
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.1.0'\n"),
        )
        .unwrap();
        fs::write(package.join("src/lib.rs"), "fn run() {}\n").unwrap();
    }
    let output = doctor(root, &["hotspots", "--crate", "example", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 1);
    assert_eq!(
        report["files"][0]["file"],
        "crates/modules/candidate-11/src/lib.rs"
    );
    let output = doctor(root, &["--crate", "exampl", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("Ambiguous crate 'exampl'"));
    assert!(error.contains("candidate-00"));
    assert!(error.contains("candidate-09"));
    assert!(!error.contains("candidate-10"));
    assert!(!error.contains("candidate-11"));
    assert!(error.contains("(2 more)"));
}

#[test]
fn crate_resolution_and_reports_use_the_same_findings() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = root.join("crates/modules/rustok-forum/src");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.parent().unwrap().join("Cargo.toml"),
        "[package]\nname = 'rustok-forum'\nversion = '0.1.0'\n",
    )
    .unwrap();
    fs::write(source.join("service.rs"), b"include!(\"local.rs\");\n").unwrap();
    let output = doctor(
        root,
        &[
            "--crate",
            "forum",
            "--markdown-report",
            "report.md",
            "--csv",
            "report.csv",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let markdown = fs::read_to_string(root.join("report.md")).unwrap();
    let csv = fs::read_to_string(root.join("report.csv")).unwrap();
    assert!(markdown.contains("P-ZERO-INCLUDE"));
    assert!(markdown.contains("`rustok-forum`"));
    assert!(csv.contains("P-ZERO-INCLUDE"));
    assert!(csv.contains("crates/modules/rustok-forum/src/service.rs"));
    assert!(csv.contains("high"));
}

#[test]
fn requested_reports_are_written_for_json_and_clean_scans() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), b"include!(\"local.rs\");\n").unwrap();
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--json",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
            "--patch",
            "report.patch",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["total_findings"], 1);
    assert!(
        fs::read_to_string(root.join("report.csv"))
            .unwrap()
            .contains("P-ZERO-INCLUDE")
    );
    assert!(
        fs::read_to_string(root.join("report.md"))
            .unwrap()
            .contains("P-ZERO-INCLUDE")
    );
    assert!(
        fs::read_to_string(root.join("report.patch"))
            .unwrap()
            .contains("P-ZERO-INCLUDE")
    );

    fs::write(root.join("source.rs"), b"fn clean() {}\n").unwrap();
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--json",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
            "--patch",
            "report.patch",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["total_findings"], 0);
    assert!(
        !fs::read_to_string(root.join("report.csv"))
            .unwrap()
            .contains("P-ZERO-INCLUDE")
    );
    assert!(
        !fs::read_to_string(root.join("report.md"))
            .unwrap()
            .contains("P-ZERO-INCLUDE")
    );
    assert!(fs::read(root.join("report.patch")).unwrap().is_empty());

    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--json",
            "--csv",
            "missing/report.csv",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let output = doctor(root, &["--json", "--github-annotations"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn output_paths_cannot_overwrite_sources_or_each_other() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let original = b"include!(\"local.rs\");\n";
    fs::write(root.join("source.rs"), original).unwrap();
    let output = doctor(root, &["--path", "source.rs", "--csv", "source.rs"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read(root.join("source.rs")).unwrap(), original);
    let output = doctor(
        root,
        &["--path", "source.rs", "--csv", "same", "--patch", "same"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(!root.join("same").exists());
    let output = doctor(root, &["--crate", "missing,also_missing", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    for name in ["rustok-forum", "rustok-forum-extra"] {
        let package = root.join("crates/modules").join(name);
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.1.0'\n"),
        )
        .unwrap();
    }
    let output = doctor(root, &["--crate", "forum,missing", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let output = doctor(root, &["--crate", "foru", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Ambiguous crate"));
}

#[test]
fn report_output_preflight_checks_capture_and_selected_inputs() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    let capture = root.join("cargo.jsonl");
    write_cargo_capture(&capture, &[], Some(true));
    let before = fs::read(&capture).unwrap();
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--csv",
            "clean.csv",
            "--markdown-report",
            "nested/../cargo.jsonl",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo diagnostics input"));
    assert!(!root.join("clean.csv").exists());
    assert_eq!(fs::read(&capture).unwrap(), before);

    #[cfg(unix)]
    {
        let source = root.join("source.txt");
        let original = b"fn clean() {}\n";
        fs::write(&source, original).unwrap();
        std::os::unix::fs::symlink(&source, root.join("alias.rs")).unwrap();
        let output = doctor(root, &["--path", "alias.rs", "--csv", "source.txt"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("scanned source"));
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn report_outputs_cannot_replace_or_create_unscanned_rust_sources() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    let original = b"pub fn other() -> u32 { 7 }\n";
    fs::write(root.join("other.rs"), original).unwrap();

    for flag in ["--csv", "--markdown-report", "--patch"] {
        let output = doctor(root, &["--path", "source.rs", flag, "other.rs"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Rust source"));
        assert_eq!(fs::read(root.join("other.rs")).unwrap(), original);
    }
    for flag in ["--markdown-report", "--patch"] {
        let output = doctor(
            root,
            &[
                "--path",
                "source.rs",
                "--csv",
                "clean.csv",
                flag,
                "missing.rs",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(!root.join("missing.rs").exists());
        assert!(!root.join("clean.csv").exists());
    }
}

#[cfg(unix)]
#[test]
fn report_outputs_cannot_replace_unscanned_rust_source_through_symlink() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    let original = b"pub fn other() -> u32 { 7 }\n";
    fs::write(root.join("other.rs"), original).unwrap();
    std::os::unix::fs::symlink(root.join("other.rs"), root.join("alias.csv")).unwrap();
    let output = doctor(root, &["--path", "source.rs", "--csv", "alias.csv"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Rust source"));
    assert_eq!(fs::read(root.join("other.rs")).unwrap(), original);
}

#[test]
fn report_outputs_cannot_replace_or_create_cargo_manifests() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(root.join("nested/source.rs"), "fn main() {}\n").unwrap();
    let manifest = b"[package]\nname = 'example'\nversion = '0.1.0'\n";
    fs::write(root.join("Cargo.toml"), manifest).unwrap();

    for flag in ["--csv", "--markdown-report", "--patch"] {
        let output = doctor(root, &["--path", "nested", flag, "Cargo.toml"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo manifest"));
        assert_eq!(fs::read(root.join("Cargo.toml")).unwrap(), manifest);
    }

    let output = doctor(
        root,
        &[
            "--path",
            "nested",
            "--csv",
            "clean.csv",
            "--markdown-report",
            "nested/Cargo.toml",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.join("nested/Cargo.toml").exists());
    assert!(!root.join("clean.csv").exists());
}

#[cfg(unix)]
#[test]
fn report_outputs_cannot_replace_a_cargo_manifest_through_a_symlink() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    let manifest = b"[package]\nname = 'example'\nversion = '0.1.0'\n";
    fs::write(root.join("Cargo.toml"), manifest).unwrap();
    std::os::unix::fs::symlink(root.join("Cargo.toml"), root.join("alias.csv")).unwrap();

    let output = doctor(root, &["--path", "source.rs", "--csv", "alias.csv"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo manifest"));
    assert_eq!(fs::read(root.join("Cargo.toml")).unwrap(), manifest);
}

#[test]
fn report_outputs_cannot_replace_or_create_cargo_lockfiles() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    let lock = b"version = 4\n";
    fs::write(root.join("Cargo.lock"), lock).unwrap();

    for flag in ["--csv", "--markdown-report", "--patch"] {
        let output = doctor(root, &["--path", "source.rs", flag, "Cargo.lock"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo lockfile"));
        assert_eq!(fs::read(root.join("Cargo.lock")).unwrap(), lock);
    }
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--csv",
            "clean.csv",
            "--markdown-report",
            "nested/Cargo.lock",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.join("nested/Cargo.lock").exists());
    assert!(!root.join("clean.csv").exists());
}

#[test]
fn report_outputs_cannot_replace_tracked_non_rust_files() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    fs::write(root.join("README.md"), "committed documentation\n").unwrap();
    fs::write(root.join("report1.csv"), "configuration\n").unwrap();
    fs::write(root.join("missing.md"), "indexed documentation\n").unwrap();
    git(
        root,
        &[
            "add",
            "--",
            "source.rs",
            "README.md",
            "report1.csv",
            "missing.md",
        ],
    );
    let index = fs::read(root.join(".git/index")).unwrap();
    fs::write(root.join("README.md"), "uncommitted documentation\n").unwrap();
    fs::remove_file(root.join("missing.md")).unwrap();

    for flag in ["--csv", "--markdown-report", "--patch"] {
        let output = doctor(root, &["--path", "source.rs", flag, "README.md"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Git-tracked file"));
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            "uncommitted documentation\n"
        );
    }
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--csv",
            "clean.csv",
            "--markdown-report",
            "missing.md",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.join("clean.csv").exists());
    assert!(!root.join("missing.md").exists());

    // Literal names are not glob pathspecs. Untracked report files can
    // be created and updated without changing the tracked configuration.
    for _ in 0..2 {
        let output = doctor(root, &["--path", "source.rs", "--csv", "report[1].csv"]);
        assert!(output.status.success(), "{output:?}");
    }
    assert!(
        fs::read_to_string(root.join("report[1].csv"))
            .unwrap()
            .contains("pattern_id")
    );
    assert_eq!(
        fs::read_to_string(root.join("report1.csv")).unwrap(),
        "configuration\n"
    );
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
}

#[cfg(unix)]
#[test]
fn report_outputs_cannot_replace_tracked_files_through_aliases() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    let original = "tracked documentation\n";
    fs::write(root.join("README.md"), original).unwrap();
    symlink(root.join("README.md"), root.join("alias.csv")).unwrap();
    let external = dir.path().join("external.csv");
    fs::write(&external, "external report\n").unwrap();
    symlink(&external, root.join("tracked-alias.csv")).unwrap();
    git(&root, &["add", "--", "README.md", "tracked-alias.csv"]);
    fs::create_dir(root.join("sub")).unwrap();
    for target in ["alias.csv", "sub/../README.md", "tracked-alias.csv"] {
        let output = doctor(&root, &["--path", "source.rs", "--csv", target]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Git-tracked file"));
    }
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        original
    );
    assert_eq!(fs::read_to_string(&external).unwrap(), "external report\n");

    // Untracked aliases to an external regular report remain supported.
    symlink(&external, root.join("untracked-alias.csv")).unwrap();
    let output = doctor(
        &root,
        &["--path", "source.rs", "--csv", "untracked-alias.csv"],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(
        fs::read_to_string(&external)
            .unwrap()
            .contains("pattern_id")
    );
}

#[test]
fn report_outputs_cannot_replace_git_metadata() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    git(root, &["add", "source.rs"]);
    let index = fs::read(root.join(".git/index")).unwrap();
    for flag in ["--csv", "--markdown-report", "--patch"] {
        let output = doctor(root, &["--path", "source.rs", flag, ".git/index"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Git metadata"));
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    }
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--csv",
            "clean.csv",
            "--patch",
            ".git/refs/heads/report",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.join(".git/refs/heads/report").exists());
    assert!(!root.join("clean.csv").exists());
    git(root, &["status", "--short"]);
}

#[test]
fn report_outputs_protect_relocated_git_index_lock_and_objects() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("repo");
    let objects = dir.path().join("objects");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&objects).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    let run = |executable: &str, args: &[&str]| {
        Command::new(executable)
            .current_dir(&root)
            .args(args)
            .env("GIT_INDEX_FILE", "custom-index.csv")
            .env("GIT_OBJECT_DIRECTORY", &objects)
            .output()
            .unwrap()
    };
    let added = run("git", &["add", "--", "source.rs"]);
    assert!(added.status.success(), "{added:?}");
    let hashed = run("git", &["hash-object", "source.rs"]);
    assert!(hashed.status.success(), "{hashed:?}");
    let oid = String::from_utf8(hashed.stdout).unwrap();
    let oid = oid.trim();
    let blob = objects.join(&oid[..2]).join(&oid[2..]);
    let index = root.join("custom-index.csv");
    let lock = root.join("custom-index.csv.lock");
    let original_index = fs::read(&index).unwrap();
    let original_blob = fs::read(&blob).unwrap();

    for target in [
        "custom-index.csv",
        "custom-index.csv.lock",
        blob.to_str().unwrap(),
    ] {
        for flag in ["--csv", "--markdown-report", "--patch"] {
            let output = run(
                env!("CARGO_BIN_EXE_rustok-doctor"),
                &["--path", "source.rs", flag, target, "--json"],
            );
            assert_eq!(output.status.code(), Some(2), "{flag} {target}: {output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("Git metadata"),
                "{output:?}"
            );
        }
    }
    assert_eq!(fs::read(&index).unwrap(), original_index);
    assert_eq!(fs::read(&blob).unwrap(), original_blob);
    assert!(!lock.exists());
    let output = run(
        env!("CARGO_BIN_EXE_rustok-doctor"),
        &[
            "--path",
            "source.rs",
            "--csv",
            "report.csv",
            "--patch",
            "custom-index.csv.lock",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!root.join("report.csv").exists());
    assert!(!lock.exists());
    let output = run(
        env!("CARGO_BIN_EXE_rustok-doctor"),
        &["--path", "source.rs", "--csv", "report.csv"],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(root.join("report.csv").exists());
    assert!(run("git", &["ls-files", "--stage"]).status.success());
    assert_eq!(
        run("git", &["cat-file", "blob", oid]).stdout,
        b"fn main() {}\n"
    );
}

#[test]
fn report_outputs_protect_missing_alternate_index_without_rejecting_normal_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    let index = root.join("alternate/index.csv");
    let run = |target: &str| {
        Command::new(env!("CARGO_BIN_EXE_rustok-doctor"))
            .current_dir(root)
            .args(["--path", "source.rs", "--csv", target])
            .env("GIT_INDEX_FILE", &index)
            .output()
            .unwrap()
    };
    let ordinary = run("report.csv");
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(root.join("report.csv").exists());
    assert!(!index.exists());
    fs::create_dir(root.join("alternate")).unwrap();
    for target in ["alternate/index.csv", "alternate/index.csv.lock"] {
        let output = run(target);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Git metadata"));
        assert!(!root.join(target).exists());
    }
    let ordinary = run("report.csv");
    assert!(ordinary.status.success(), "{ordinary:?}");
}

#[cfg(unix)]
#[test]
fn report_outputs_protect_git_index_and_object_directory_symlink_targets() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    git(&root, &["add", "--", "source.rs"]);
    let index = dir.path().join("index.csv");
    let objects = dir.path().join("objects");
    fs::rename(root.join(".git/index"), &index).unwrap();
    fs::rename(root.join(".git/objects"), &objects).unwrap();
    symlink(&index, root.join(".git/index")).unwrap();
    symlink(&objects, root.join(".git/objects")).unwrap();
    let original = fs::read(&index).unwrap();
    symlink(&index, root.join("index-alias.csv")).unwrap();
    let lock = dir.path().join("index.csv.lock");
    let object_report = objects.join("report.csv");
    for target in [
        "index-alias.csv",
        index.to_str().unwrap(),
        lock.to_str().unwrap(),
        object_report.to_str().unwrap(),
    ] {
        let output = doctor(&root, &["--path", "source.rs", "--csv", target]);
        assert_eq!(output.status.code(), Some(2), "{target}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Git metadata"),
            "{output:?}"
        );
    }
    assert_eq!(fs::read(&index).unwrap(), original);
    assert!(!lock.exists());
    assert!(!object_report.exists());
    git(&root, &["ls-files", "--stage"]);
}

#[cfg(unix)]
#[test]
fn report_outputs_cannot_replace_separate_git_metadata_or_lockfile_aliases() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().unwrap();
    let root = dir.path().join("repo");
    let metadata = dir.path().join("metadata");
    fs::create_dir(&root).unwrap();
    // The actual metadata directory need not have a .git path component.
    git(
        &root,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            metadata.to_str().unwrap(),
        ],
    );
    fs::write(root.join("source.rs"), "fn main() {}\n").unwrap();
    git(&root, &["add", "source.rs"]);
    let pointer = fs::read(root.join(".git")).unwrap();
    let index = fs::read(metadata.join("index")).unwrap();
    let lock = b"version = 4\n";
    fs::write(root.join("Cargo.lock"), lock).unwrap();
    symlink(metadata.join("index"), root.join("alias.csv")).unwrap();
    symlink(root.join("Cargo.lock"), root.join("lock.csv")).unwrap();

    for target in [
        ".git",
        "alias.csv",
        metadata.join("index").to_str().unwrap(),
    ] {
        let output = doctor(&root, &["--path", "source.rs", "--csv", target]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Git metadata"));
    }
    let output = doctor(&root, &["--path", "source.rs", "--csv", "lock.csv"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo lockfile"));
    assert_eq!(fs::read(root.join(".git")).unwrap(), pointer);
    assert_eq!(fs::read(metadata.join("index")).unwrap(), index);
    assert_eq!(fs::read(root.join("Cargo.lock")).unwrap(), lock);
    let output = doctor(&root, &["--path", "source.rs", "--csv", "normal.csv"]);
    assert!(output.status.success(), "{output:?}");
    assert!(root.join("normal.csv").is_file());

    git(
        &root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.test",
            "commit",
            "-qm",
            "source",
        ],
    );
    let linked = dir.path().join("linked");
    git(
        &root,
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    let shared_config = fs::read(metadata.join("config")).unwrap();
    let shared_path = metadata.join("config");
    let output = doctor(
        &linked,
        &[
            "--path",
            "source.rs",
            "--csv",
            shared_path.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Git metadata"));
    assert_eq!(fs::read(shared_path).unwrap(), shared_config);
    git(&linked, &["status", "--short"]);
}

#[test]
fn annotations_escape_file_properties() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("source,part.rs"),
        b"include!(\"local.rs\");\n",
    )
    .unwrap();
    let output = doctor(
        dir.path(),
        &[
            "--path",
            "source,part.rs",
            "--github-annotations",
            "--suggest-fixes",
        ],
    );
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.lines().any(|line| {
        line.contains("file=source%2Cpart.rs,") && line.contains("Suggested fix.")
    }));
}

#[test]
fn pr_gate_keeps_notices_visible_and_separates_blockers_from_incomplete_results() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = root.join("source.rs");
    let existing = "include!(\"legacy_local.rs\");\nfn example() {}\n";
    fs::write(&source, existing).unwrap();
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let gate = [
        "hygiene",
        "--diff",
        "HEAD",
        "--only-new",
        "--strict",
        "--suggest-fixes",
        "--github-annotations",
    ];
    let advisory = "// The unchanged finding moves down one line.\ninclude!(\"legacy_local.rs\");\n#[allow(clippy::too_many_arguments)]\nfn example() {}\n";
    fs::write(&source, advisory).unwrap();
    let ok = doctor(root, &gate);
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");
    let out = String::from_utf8(ok.stdout).unwrap();
    assert!(
        out.contains("1 matching baseline findings omitted"),
        "{out}"
    );
    assert!(
        out.lines().any(|line| {
            line.starts_with("::notice file=source.rs,")
                && line.contains("title=P-LINT-SUPPRESSION")
        }),
        "{out}"
    );
    assert!(!out.contains("P-ZERO-INCLUDE"), "{out}");

    let blocking = format!("{advisory}include!(\"new_local.rs\");\n");
    fs::write(&source, &blocking).unwrap();
    let rejected = doctor(root, &gate);
    assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
    let out = String::from_utf8(rejected.stdout).unwrap();
    assert_eq!(
        out.lines()
            .filter(|line| {
                line.starts_with("::warning file=source.rs,")
                    && line.contains("title=P-ZERO-INCLUDE")
            })
            .count(),
        1,
        "{out}"
    );

    fs::write(&source, format!("{blocking}fn unfinished(")).unwrap();
    let incomplete = doctor(root, &gate);
    assert_eq!(incomplete.status.code(), Some(2), "{incomplete:?}");
    let out = String::from_utf8(incomplete.stdout).unwrap();
    assert!(out.contains("AST coverage incomplete"), "{out}");
}

#[test]
fn strict_gate_distinguishes_custom_include_from_builtin() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = r#"
mod local {
    macro_rules! include { ($name:literal) => {const LABEL: &str = $name;}; }
    pub(crate) use include;
}
local::include!("report_name.rs");
"#;
    let path = root.join("source.rs");
    let run = || doctor(root, &["--path", "source.rs", "--strict", "--json"]);
    fs::write(&path, source).unwrap();
    let custom = run();
    assert_eq!(custom.status.code(), Some(0), "{custom:?}");
    let report: Value = serde_json::from_slice(&custom.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    assert_eq!(report["ast_parse_failures"], json!([]));

    fs::write(&path, source.replace("local::include!", "std::include!")).unwrap();
    let builtin = run();
    assert_eq!(builtin.status.code(), Some(1), "{builtin:?}");
    let report: Value = serde_json::from_slice(&builtin.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], "P-ZERO-INCLUDE");
    assert_eq!(report["findings"][0]["line"], 6);
}

#[test]
fn strict_mode_rejects_multiline_include() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("source.rs"),
        b"include!(\n \"local.rs\"\n);\n",
    )
    .unwrap();
    let output = doctor(dir.path(), &["--path", "source.rs", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["findings"][0]["pattern_id"], "P-ZERO-INCLUDE");
    assert_eq!(report["findings"][0]["line"], 1);
}

#[cfg(target_os = "linux")]
#[test]
fn filesystem_selection_budget_is_shared_across_roots_before_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let chain = vec!["d".repeat(12); 248].join("/");
    for owner in ["crates", "apps"] {
        let path = root.join(owner).join(&chain);
        fs::create_dir_all(&path).unwrap();
        for i in 0..5400 {
            fs::write(path.join(format!("file_{i:05}.rs")), "").unwrap();
        }
    }
    // Each root fits independently, but their combined selected paths do
    // not. No source reading or report destination may happen on overflow.
    let output = doctor(
        root,
        &["hotspots", "--path", "crates", "--top", "1", "--json"],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 5400);
    let csv = root.join("report.csv");
    fs::write(&csv, "previous report\n").unwrap();
    for args in [
        &[
            "--all",
            "--summary-only",
            "--csv",
            "report.csv",
            "--markdown-report",
            "report.md",
        ][..],
        &["hotspots", "--all", "--json"][..],
    ] {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("filesystem selection exceeds 33554432 byte budget")
        );
    }
    assert_eq!(fs::read_to_string(csv).unwrap(), "previous report\n");
    assert!(!root.join("report.md").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn deep_discovery_does_not_hold_ancestor_directory_descriptors() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut deep = root.to_path_buf();
    for _ in 0..128 {
        deep.push("d");
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(root.join("root.rs"), "fn root() {}\n").unwrap();
    fs::write(deep.join("deep.rs"), "include!(\"local.rs\");\n").unwrap();
    let sibling = root.join("sibling");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("other.rs"), "fn other() {}\n").unwrap();
    for name in ["target", "node_modules", ".git"] {
        fs::create_dir(deep.join(name)).unwrap();
        fs::write(
            deep.join(name).join("excluded.rs"),
            "include!(\"excluded.rs\");",
        )
        .unwrap();
    }
    std::os::unix::fs::symlink(root, deep.join("ancestor-link")).unwrap();
    std::os::unix::fs::symlink(root.join("root.rs"), deep.join("alias.rs")).unwrap();
    for subcommand in ["hygiene", "hotspots"] {
        let args = [subcommand, "--path", ".", "--json"];
        let normal = doctor(root, &args);
        let limited = command(
            root,
            "sh",
            &[
                &[
                    "-c",
                    "ulimit -n 32 && exec \"$@\"",
                    "sh",
                    env!("CARGO_BIN_EXE_rustok-doctor"),
                ],
                &args[..],
            ]
            .concat(),
        );
        assert_eq!(normal.status.code(), Some(0), "{normal:?}");
        assert_eq!(limited.status.code(), normal.status.code(), "{limited:?}");
        assert_eq!(limited.stdout, normal.stdout);
        assert_eq!(limited.stderr, normal.stderr);
        let report: Value = serde_json::from_slice(&limited.stdout).unwrap();
        if subcommand == "hotspots" {
            assert_eq!(report["selected_files"], 3);
            assert_eq!(report["ranked_files"], 3);
        } else {
            assert_eq!(report["scanned_files"], 3);
            assert_eq!(report["total_findings"], 1);
            assert_eq!(
                report["findings"][0]["file"],
                deep.join("deep.rs")
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
            );
        }
    }
    // Explicitly selected files still bypass descendant traversal/exclusions.
    let selected = deep.join("target").join("excluded.rs");
    let output = doctor(
        root,
        &["hotspots", "--path", selected.to_str().unwrap(), "--json"],
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 1);
}

#[test]
fn hotspots_rank_selected_files_and_exclude_generated_and_vendored() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::create_dir_all(root.join("vendor")).unwrap();
    fs::create_dir_all(root.join("VENDORED-abc")).unwrap();
    fs::create_dir_all(root.join("vendored_abc")).unwrap();
    fs::create_dir_all(root.join("vendorish")).unwrap();
    fs::write(root.join("src/long.rs"), "a\nb\nc\n").unwrap();
    fs::write(root.join("src/short.rs"), "a\n").unwrap();
    fs::write(root.join("tests/test.rs"), "a\nb\n").unwrap();
    fs::write(root.join("src/generated.rs"), "// @generated\na\nb\nc\nd\n").unwrap();
    fs::write(root.join("vendor/copied.rs"), "a\nb\nc\nd\n").unwrap();
    fs::write(root.join("VENDORED-abc/upper.rs"), "a\nb\nc\nd\n").unwrap();
    fs::write(root.join("vendored_abc/under.rs"), "a\nb\nc\nd\n").unwrap();
    fs::write(root.join("vendorish/ordinary.rs"), "a\n").unwrap();
    let output = doctor(root, &["hotspots", "--path", ".", "--top", "2", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 8);
    assert_eq!(report["ranked_files"], 4);
    assert_eq!(report["excluded_generated"], 1);
    assert_eq!(report["excluded_vendor"], 3);
    assert_eq!(report["files"][0]["file"], "src/long.rs");
    assert_eq!(report["files"][0]["lines"], 3);
    assert_eq!(report["files"][1]["kind"], "test");
    assert_eq!(
        doctor(root, &["hotspots", "--top", "0"]).status.code(),
        Some(2)
    );
}

#[test]
fn hotspots_keeps_only_the_requested_prefix_with_stable_ties() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for index in (0..64).rev() {
        let path = root.join(format!("file {index:02}.rs"));
        fs::write(path, "// fixture\n".repeat(index % 4 + 1)).unwrap();
    }
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("tests/example.rs"), "// fixture\n".repeat(4)).unwrap();
    fs::write(
        root.join("generated.rs"),
        format!("// @generated\n{}", "// body\n".repeat(100)),
    )
    .unwrap();
    let run = |limit: Option<&str>| {
        let mut args = vec!["hotspots", "--path", ".", "--json"];
        if let Some(limit) = limit {
            args.extend(["--top", limit]);
        }
        let output = doctor(root, &args);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    let expected = (0..4)
        .rev()
        .flat_map(|count| {
            let entries = (count..64).step_by(4).map(move |index| {
                json!({"file": format!("file {index:02}.rs"), "lines": count + 1, "kind": "source"})
            });
            let fixture = (count == 3)
                .then(|| json!({"file": "tests/example.rs", "lines": 4, "kind": "test"}));
            entries.chain(fixture)
        })
        .collect::<Vec<_>>();
    for (limit, length) in [
        (Some("1"), 1),
        (Some("16"), 16),
        (None, 20),
        (Some("200"), 65),
    ] {
        let report = run(limit);
        assert_eq!(report["selected_files"], 66);
        assert_eq!(report["ranked_files"], 65);
        assert_eq!(report["excluded_generated"], 1);
        assert_eq!(report["files"], json!(expected[..length]));
    }

    // A later source still needs full validation even with a much longer
    // file already occupying the sole ranking slot.
    fs::write(root.join("00-leader.rs"), "\n".repeat(100)).unwrap();
    let mut invalid = b"\n".repeat(20);
    invalid.push(0xff);
    fs::write(root.join("zz-invalid.rs"), invalid).unwrap();
    let output = doctor(root, &["hotspots", "--path", ".", "--top", "1", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("zz-invalid.rs"));
}

#[test]
fn hotspots_json_keeps_the_existing_pretty_report_bytes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("tests/данные fixture.rs"), "fn sample() {}\n").unwrap();
    fs::write(root.join("generated.rs"), "// @generated\n").unwrap();
    let output = doctor(root, &["hotspots", "--path", ".", "--json"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        r#"{
  "excluded_generated": 1,
  "excluded_vendor": 0,
  "files": [
    {
      "file": "tests/данные fixture.rs",
      "kind": "test",
      "lines": 1
    }
  ],
  "ranked_files": 1,
  "selected_files": 2,
  "target": "path: ."
}
"#
    );
}

#[test]
fn hotspots_use_lexical_headers_with_the_selected_snapshot() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "baseline",
        ],
    );
    for dir in [
        "src",
        "vendored-extra",
        "vendor_tools",
        "target",
        "node_modules",
    ] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(root.join(".gitignore"), "/target/\n/node_modules/\n").unwrap();
    let fixtures = [
        (
            "src/raw.rs",
            "const TEXT: &str = r#\"\r\n// @generated\r\n\"#;\r\n".to_owned(),
        ),
        (
            "src/cooked.rs",
            "const TEXT: &str = \"\n// Do not edit\n\";\n".to_owned(),
        ),
        (
            "src/bom.rs",
            "\u{feff}// @GENERATED\r\nfn generated() {}\r\n".to_owned(),
        ),
        (
            "src/block.rs",
            "/* header\n * Automatically generated\n */\n".to_owned(),
        ),
        (
            "src/block_plain.rs",
            "/* header\nAutomatically generated\n*/\n".to_owned(),
        ),
        (
            "src/block_inline.rs",
            "/* header */ const VALUE: u8 = 0; // Do not edit\n".to_owned(),
        ),
        (
            "src/twenty.rs",
            format!("{}// @generated\n", "\n".repeat(19)),
        ),
        ("src/late.rs", format!("{}// @generated\n", "\n".repeat(20))),
        (
            "src/inline.rs",
            "const VALUE: u8 = 0; // Do not edit\n".to_owned(),
        ),
        ("vendored-extra/copied.rs", "fn copied() {}\n".to_owned()),
        ("vendor_tools/owned.rs", "fn owned() {}\n".to_owned()),
        ("target/ignored.rs", "// @generated\n".to_owned()),
        ("node_modules/ignored.rs", "// @generated\n".to_owned()),
    ];
    for (path, contents) in fixtures {
        fs::write(root.join(path), contents).unwrap();
    }
    git(
        root,
        &["add", "--", "src", "vendored-extra", "vendor_tools"],
    );
    fs::write(root.join("src/raw.rs"), "// @generated\n").unwrap();
    fs::write(root.join("src/bom.rs"), "fn handwritten() {}\n").unwrap();

    let read = |flags: &[&str]| {
        let output = doctor(
            root,
            &[&["hotspots", "--top", "20", "--json"], flags].concat(),
        );
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["selected_files"], 11);
        assert_eq!(report["ranked_files"], 6);
        assert_eq!(report["excluded_vendor"], 1);
        assert_eq!(report["excluded_generated"], 4);
        report["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["file"].as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let expected_worktree: std::collections::BTreeSet<_> = [
        "src/block_inline.rs",
        "src/bom.rs",
        "src/cooked.rs",
        "src/inline.rs",
        "src/late.rs",
        "vendor_tools/owned.rs",
    ]
    .map(str::to_owned)
    .into();
    for flags in [&["--path", "."][..], &["--changed"], &["--diff", "HEAD"]] {
        assert_eq!(read(flags), expected_worktree);
    }
    let mut expected_index = expected_worktree;
    expected_index.remove("src/bom.rs");
    expected_index.insert("src/raw.rs".to_owned());
    assert_eq!(read(&["--staged"]), expected_index);
}

#[test]
fn hotspots_validate_working_file_bodies_and_count_physical_lines() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let ordinary = root.join("ordinary.rs");
    let generated = root.join("generated.rs");
    fs::write(
        &ordinary,
        format!("{}последняя строка", "\r\n".repeat(8193)),
    )
    .unwrap();
    fs::write(
        &generated,
        format!("\u{feff}// @generated\r\n{}", "// body\r\n".repeat(48)),
    )
    .unwrap();
    fs::write(root.join("empty.rs"), "").unwrap();
    let run = || doctor(root, &["hotspots", "--path", ".", "--json"]);
    let output = run();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 3);
    assert_eq!(report["excluded_generated"], 1);
    assert_eq!(
        report["files"],
        json!([
            {"file": "ordinary.rs", "lines": 8194, "kind": "source"},
            {"file": "empty.rs", "lines": 0, "kind": "source"}
        ])
    );

    let mut broken = fs::read(&generated).unwrap();
    broken.push(0xff);
    fs::write(&generated, broken).unwrap();
    let output = run();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("generated.rs:"));
}

#[test]
fn hotspots_stream_long_body_lines_and_fail_closed_on_large_headers() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = root.join("large.rs");
    // The body exceeds the hygiene byte limit but does not need lexical views.
    // The multibyte character straddles a body-read boundary in a fixed chunk.
    let content = format!(
        "{}{}🦀{}\r\n// @generated",
        "\n".repeat(20),
        "x".repeat(8191),
        "y".repeat(4 * 1024 * 1024),
    );
    fs::write(&source, &content).unwrap();
    git(root, &["add", "--", "large.rs"]);
    let working = doctor(root, &["hotspots", "--path", ".", "--json"]);
    assert!(working.status.success(), "{working:?}");
    let report: Value = serde_json::from_slice(&working.stdout).unwrap();
    assert_eq!(report["excluded_generated"], 0);
    assert_eq!(report["files"][0]["lines"], 22);

    // An incomplete/oversized header cannot establish generated-file status.
    fs::write(
        &source,
        format!("//{} @generated", "x".repeat(2 * 1024 * 1024)),
    )
    .unwrap();
    let working = doctor(root, &["hotspots", "--path", ".", "--json"]);
    assert_eq!(working.status.code(), Some(2), "{working:?}");
    assert!(working.stdout.is_empty());
    assert!(String::from_utf8_lossy(&working.stderr).contains("hotspots generated header exceeds"));
    let staged = doctor(root, &["hotspots", "--staged", "--json"]);
    assert!(staged.status.success(), "{staged:?}");
    let report: Value = serde_json::from_slice(&staged.stdout).unwrap();
    assert_eq!(report["files"][0]["lines"], 22);

    git(root, &["add", "--", "large.rs"]);
    let staged = doctor(root, &["hotspots", "--staged", "--json"]);
    assert_eq!(staged.status.code(), Some(2), "{staged:?}");
    assert!(staged.stdout.is_empty());
    assert!(String::from_utf8_lossy(&staged.stderr).contains("hotspots generated header exceeds"));
}

#[test]
fn hotspots_measure_staged_contents() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir(root.join("tests")).unwrap();
    fs::create_dir(root.join("vendored_fixture")).unwrap();
    let source = "// Данные\r\nfn example() {}\r\n// no final newline";
    for file in ["a.rs", "b.rs"] {
        fs::write(root.join(file), source).unwrap();
    }
    fs::write(
        root.join("aaa.rs"),
        format!("{}fn end() {{}}", "// Данные\r\n".repeat(8193)),
    )
    .unwrap();
    fs::write(root.join("tests/example.rs"), "fn test_fixture() {}\n").unwrap();
    fs::write(root.join("empty.rs"), "").unwrap();
    fs::write(
        root.join("generated.rs"),
        "\u{feff}// @generated\r\nfn generated() {}\n",
    )
    .unwrap();
    fs::write(root.join("vendored_fixture/ignored.rs"), [0xff]).unwrap();
    git(root, &["add", "--all"]);
    fs::write(root.join("a.rs"), "fn working_only() {}\n").unwrap();
    fs::remove_file(root.join("b.rs")).unwrap();

    let output = doctor(root, &["hotspots", "--staged", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["selected_files"], 7);
    assert_eq!(report["ranked_files"], 5);
    assert_eq!(report["excluded_generated"], 1);
    assert_eq!(report["excluded_vendor"], 1);
    assert_eq!(
        report["files"],
        json!([
            {"file": "aaa.rs", "lines": 8194, "kind": "source"},
        {"file": "a.rs", "lines": 3, "kind": "source"},
            {"file": "b.rs", "lines": 3, "kind": "source"},
            {"file": "tests/example.rs", "lines": 1, "kind": "test"},
            {"file": "empty.rs", "lines": 0, "kind": "source"}
        ])
    );
}

#[test]
fn confidence_and_severity_filters_cannot_hide_gate_findings() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("source.rs"),
        "include!(\"local.rs\");\nfn run(v: Option<u8>) { v.unwrap(); }\n",
    )
    .unwrap();
    for args in [
        &["--severity", "P0", "--fail-on", "P1"][..],
        &["--severity", "P1", "--strict"][..],
        &["--confidence", "heuristic", "--strict"][..],
        &["--confidence", "unknown"][..],
    ] {
        let output = doctor(root, &[&["--path", "source.rs"][..], args].concat());
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
    for (confidence, exit) in [("high", 1), ("heuristic", 0)] {
        let mut args = vec!["--path", "source.rs", "--confidence", confidence, "--json"];
        if confidence == "high" {
            args.extend(["--severity", "P1", "--fail-on", "P1"]);
        }
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(exit), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let findings = report["findings"].as_array().unwrap();
        assert!(!findings.is_empty());
        assert!(
            findings
                .iter()
                .all(|finding| finding["confidence"] == confidence)
        );
    }
}

#[test]
fn incomplete_ast_scan_reports_lexical_findings_and_fails_gates() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("broken.rs"),
        "include!(\"local.rs\");\nfn broken(",
    )
    .unwrap();
    let args = [
        "--path",
        "broken.rs",
        "--json",
        "--markdown-report",
        "report.md",
    ];
    let output = doctor(root, &args);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["pattern_id"] == "P-ZERO-INCLUDE")
    );
    assert_eq!(report["ast_parse_failures"][0]["file"], "broken.rs");
    assert_eq!(report["ast_parse_failures"][0]["baseline"], false);
    assert!(
        fs::read_to_string(root.join("report.md"))
            .unwrap()
            .contains("AST coverage incomplete")
    );

    let gated = doctor(root, &[&args[..], &["--strict"]].concat());
    assert_eq!(gated.status.code(), Some(2), "{gated:?}");
    let gated_report: Value = serde_json::from_slice(&gated.stdout).unwrap();
    assert_eq!(report, gated_report);
    let text = doctor(root, &["--path", "broken.rs", "--fail-on", "P0"]);
    assert_eq!(text.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&text.stdout).contains("AST coverage incomplete"));
}

#[test]
fn delimiter_depth_failure_retains_lexical_report_and_other_files() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = format!(
        "include!(\"local.rs\");\nfn nested() {{ let _ = {}0{}; }}\n",
        "{ ".repeat(1024),
        " }".repeat(1024),
    );
    fs::write(root.join("deep.rs"), &source).unwrap();
    let safe = format!(
        "fn literal() {{ let _ = r#\"{}\"#; /* {} */ }}",
        "{".repeat(1024),
        "[".repeat(1024),
    );
    fs::write(root.join("literal.rs"), safe).unwrap();
    for index in 0..20 {
        fs::write(root.join(format!("clean_{index}.rs")), "fn clean() {}").unwrap();
    }
    let serial = doctor(root, &["--path", ".", "--json", "--threads", "1"]);
    assert!(serial.status.success(), "{serial:?}");
    let parallel = doctor(
        root,
        &["--path", ".", "--json", "--threads", "4", "--strict"],
    );
    assert_eq!(parallel.status.code(), Some(2), "{parallel:?}");
    assert_eq!(serial.stdout, parallel.stdout);
    let report: Value = serde_json::from_slice(&serial.stdout).unwrap();
    let failures = report["ast_parse_failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0]["file"], "deep.rs");
    assert_eq!(failures[0]["baseline"], false);
    assert!(
        failures[0]["message"]
            .as_str()
            .unwrap()
            .contains("line 2: AST delimiter nesting")
    );
    assert_eq!(report["scanned_files"], 22);
    assert!(
        report["findings"].as_array().unwrap().iter().any(
            |finding| finding["file"] == "deep.rs" && finding["pattern_id"] == "P-ZERO-INCLUDE"
        )
    );
    assert_eq!(fs::read_to_string(root.join("deep.rs")).unwrap(), source);
}

#[test]
fn delimiter_depth_failure_distinguishes_git_baseline_and_staged_source() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let deep = format!(
        "fn nested() {{ let _ = {}0{}; }}",
        "(".repeat(1024),
        ")".repeat(1024)
    );
    fs::write(root.join("source.rs"), &deep).unwrap();
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "deep",
        ],
    );
    fs::write(root.join("source.rs"), "fn clean() {}").unwrap();
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ast_parse_failures"][0]["baseline"], true);
    assert_eq!(report["total_findings"], 0);
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "clean",
        ],
    );
    fs::write(root.join("source.rs"), &deep).unwrap();
    git(root, &["add", "source.rs"]);
    fs::write(root.join("source.rs"), "fn clean() {}").unwrap();
    let output = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ast_parse_failures"][0]["baseline"], false);
    assert_eq!(report["ast_parse_failures"][0]["file"], "source.rs");
}

#[test]
fn pagination_review_rejects_deep_source_and_dto_without_aborting() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let deep = format!(
        "fn nested() {{ let _ = {}0{}; }}",
        "{ ".repeat(1024),
        " }".repeat(1024)
    );
    fs::write(root.join("deep.rs"), deep).unwrap();
    fs::write(
        root.join("owner.rs"),
        "struct Owner; impl Owner { fn page(&self) {} }",
    )
    .unwrap();
    for (source, dto, expected) in [
        (
            "deep.rs",
            "owner.rs",
            "source AST delimiter nesting exceeds safety limit",
        ),
        (
            "owner.rs",
            "deep.rs",
            "DTO AST delimiter nesting exceeds safety limit",
        ),
    ] {
        let output = doctor(
            root,
            &[
                "pagination-review",
                "--path",
                source,
                "--owner",
                "Owner::page",
                "--input",
                "input:Owner",
                "--dto",
                dto,
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
}

#[test]
fn recursive_punctuation_failure_preserves_lexical_findings_and_parallel_report() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let sources = [
        (
            "angle.rs",
            format!(
                "type Deep = {}u8{};",
                "Option<".repeat(256),
                ">".repeat(256)
            ),
        ),
        (
            "angle_comma.rs",
            format!(
                "type Deep = {}u8{};",
                "Result<u8, ".repeat(512),
                ">".repeat(512)
            ),
        ),
        (
            "postfix.rs",
            format!(
                "fn f() {{ let _ = 0_u64{}; }}",
                ".wrapping_add(1)".repeat(512)
            ),
        ),
        (
            "unary.rs",
            format!("fn f() {{ let _ = {}true; }}", "!".repeat(2048)),
        ),
        (
            "binary.rs",
            format!("fn f() {{ let _ = {}true; }}", "true && ".repeat(8192)),
        ),
    ];
    for (name, source) in sources {
        fs::write(
            root.join(name),
            format!("include!(\"local.rs\");\n{source}"),
        )
        .unwrap();
    }
    for index in 0..20 {
        fs::write(root.join(format!("clean_{index}.rs")), "fn clean() {}").unwrap();
    }
    let serial = doctor(root, &["--path", ".", "--json", "--threads", "1"]);
    assert!(serial.status.success(), "{serial:?}");
    let parallel = doctor(
        root,
        &["--path", ".", "--json", "--threads", "4", "--strict"],
    );
    assert_eq!(parallel.status.code(), Some(2), "{parallel:?}");
    assert_eq!(serial.stdout, parallel.stdout);
    let report: Value = serde_json::from_slice(&serial.stdout).unwrap();
    let failures = report["ast_parse_failures"].as_array().unwrap();
    assert_eq!(failures.len(), 5);
    assert!(failures.iter().all(|failure| {
        failure["message"]
            .as_str()
            .unwrap()
            .contains("line 2: AST recursive punctuation")
    }));
    assert_eq!(report["scanned_files"], 25);
    assert_eq!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["pattern_id"] == "P-ZERO-INCLUDE")
            .count(),
        5
    );
}

#[test]
fn recursive_expression_token_failure_preserves_lexical_findings_and_parallel_report() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cases = [
        (
            "return.rs",
            format!("fn f() {{ {}0; }}", "return ".repeat(1024)),
        ),
        (
            "break.rs",
            format!("fn f() {{ loop {{ {}0; }} }}", "break ".repeat(512)),
        ),
        (
            "yield.rs",
            format!("fn f() {{ {}0; }}", "yield ".repeat(1024)),
        ),
        (
            "assignment.rs",
            format!("fn f() {{ {}0; }}", "a = ".repeat(1024)),
        ),
        (
            "cast.rs",
            format!("fn f() {{ let _ = 0{}; }}", " as u32".repeat(8192)),
        ),
        (
            "else_if.rs",
            format!(
                "fn f() {{ if true {{}} {}else {{}} }}",
                "else if true {} ".repeat(8192)
            ),
        ),
        (
            "if_condition.rs",
            format!(
                "fn f() {{ {}true{}; }}",
                "if ".repeat(1024),
                " {} else { false }".repeat(1024)
            ),
        ),
    ];
    for (name, source) in cases {
        fs::write(
            root.join(name),
            format!("include!(\"local.rs\");\n{source}"),
        )
        .unwrap();
    }
    for index in 0..20 {
        fs::write(root.join(format!("clean_{index}.rs")), "fn clean() {}\n").unwrap();
    }
    let serial = doctor(root, &["--path", ".", "--threads", "1", "--json"]);
    let parallel = doctor(
        root,
        &["--path", ".", "--threads", "4", "--strict", "--json"],
    );
    assert!(serial.status.success(), "{serial:?}");
    assert_eq!(parallel.status.code(), Some(2), "{parallel:?}");
    assert_eq!(serial.stdout, parallel.stdout);
    let report: Value = serde_json::from_slice(&serial.stdout).unwrap();
    assert_eq!(report["scanned_files"], 27);
    let failures = report["ast_parse_failures"].as_array().unwrap();
    assert_eq!(failures.len(), 7);
    assert!(failures.iter().all(|failure| {
        failure["message"]
            .as_str()
            .unwrap()
            .contains("line 2: AST recursive expression tokens")
    }));
    assert_eq!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["pattern_id"] == "P-ZERO-INCLUDE")
            .count(),
        7
    );
}

#[test]
fn flat_recursive_types_and_patterns_fail_closed_in_every_snapshot() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let cases = [
        (
            "arrow.rs",
            format!("type Deep = {}u8;", "fn() -> ".repeat(1024)),
            "punctuation exceeds",
        ),
        (
            "binding.rs",
            format!(
                "fn inspect(x: u8) {{ match x {{ {}_ => (), }} }}",
                "binding @ ".repeat(4096)
            ),
            "punctuation exceeds",
        ),
        (
            "box.rs",
            format!(
                "fn inspect(x: u8) {{ match x {{ {}_ => (), }} }}",
                "box ".repeat(4096)
            ),
            "expression tokens exceed",
        ),
        (
            "become.rs",
            format!("fn f() {{ {}0; }}", "become ".repeat(1024)),
            "expression tokens exceed",
        ),
    ];
    for (name, source, _) in &cases {
        fs::write(
            root.join(name),
            format!("include!(\"local.rs\");\n{source}\n"),
        )
        .unwrap();
    }
    for index in 0..24 {
        fs::write(root.join(format!("clean_{index:02}.rs")), "fn clean() {}\n").unwrap();
    }
    git(root, &["add", "--all"]);
    let verify = |output: &Output, baseline| {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let failures = report["ast_parse_failures"].as_array().unwrap();
        assert_eq!(failures.len(), cases.len());
        for (name, _, kind) in &cases {
            let failure = failures
                .iter()
                .find(|value| value["file"] == *name)
                .unwrap();
            assert_eq!(failure["baseline"], baseline);
            assert!(failure["lexical_skipped"].is_null());
            assert_eq!(
                failure["message"],
                format!("line 2: AST recursive {kind} safety limit 128")
            );
        }
        assert_eq!(
            report["total_findings"],
            if baseline { 0 } else { cases.len() }
        );
        assert_eq!(report["scanned_files"], 28);
        if !baseline {
            assert!(
                report["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|finding| finding["pattern_id"] == "P-ZERO-INCLUDE")
            );
        }
    };
    let staged = doctor(root, &["--staged", "--strict", "--json", "--threads", "1"]);
    let parallel = doctor(root, &["--staged", "--strict", "--json", "--threads", "4"]);
    verify(&staged, false);
    verify(&parallel, false);
    assert_eq!(staged.stdout, parallel.stdout);
    let working = doctor(
        root,
        &["--path", ".", "--strict", "--json", "--threads", "4"],
    );
    verify(&working, false);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for (name, _, _) in &cases {
        fs::write(root.join(name), "fn clean() {}\n").unwrap();
    }
    // Include enough changed clean files to exercise the parallel baseline
    // path as well as the serial one.
    for index in 0..24 {
        fs::write(
            root.join(format!("clean_{index:02}.rs")),
            "fn clean() {}\n\n",
        )
        .unwrap();
    }
    let mut previous = None;
    for workers in ["1", "4"] {
        let delta = doctor(
            root,
            &[
                "--diff",
                "HEAD",
                "--only-new",
                "--strict",
                "--json",
                "--threads",
                workers,
            ],
        );
        verify(&delta, true);
        if let Some(expected) = previous {
            assert_eq!(delta.stdout, expected);
        }
        previous = Some(delta.stdout);
    }
}

#[test]
fn pagination_review_rejects_flat_recursive_source_and_dto() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("deep.rs"),
        format!(
            "type Deep = {}u8{};",
            "Option<".repeat(256),
            ">".repeat(256)
        ),
    )
    .unwrap();
    fs::write(
        root.join("owner.rs"),
        "struct Owner; impl Owner { fn page(&self) {} }",
    )
    .unwrap();
    fs::write(
        root.join("returns.rs"),
        format!("fn f() {{ {}0; }}", "return ".repeat(1024)),
    )
    .unwrap();
    for (source, dto, expected) in [
        (
            "returns.rs",
            "owner.rs",
            "source AST recursive expression tokens exceed safety limit",
        ),
        (
            "owner.rs",
            "returns.rs",
            "DTO AST recursive expression tokens exceed safety limit",
        ),
        (
            "deep.rs",
            "owner.rs",
            "source AST recursive punctuation exceeds safety limit",
        ),
        (
            "owner.rs",
            "deep.rs",
            "DTO AST recursive punctuation exceeds safety limit",
        ),
    ] {
        let output = doctor(
            root,
            &[
                "pagination-review",
                "--path",
                source,
                "--owner",
                "Owner::page",
                "--input",
                "input:Owner",
                "--dto",
                dto,
                "--json",
            ],
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
}

#[test]
fn aggregate_report_budget_is_deterministic_and_preserves_earliest_source_error() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = format!("{}\n", "include!(\"local.rs\");".repeat(1000));
    // Each individual version is admitted; only the retained sum is too big.
    for index in 0..7 {
        fs::write(root.join(format!("finding_{index:02}.rs")), &source).unwrap();
    }
    for index in 0..14 {
        fs::write(root.join(format!("clean_{index:02}.rs")), "fn clean() {}\n").unwrap();
    }
    fs::write(root.join("report.csv"), "previous report\n").unwrap();
    let args = [
        "--path",
        ".",
        "--csv",
        "report.csv",
        "--markdown-report",
        "report.md",
        "--patch",
        "report.patch",
        "--summary-only",
    ];
    let serial = doctor(root, &[&args[..], &["--threads", "1"]].concat());
    let parallel = doctor(root, &[&args[..], &["--threads", "4", "--strict"]].concat());
    for output in [&serial, &parallel] {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("retained report evidence exceeds 134217728 byte budget"),
            "{output:?}"
        );
    }
    assert_eq!(serial.stderr, parallel.stderr);
    assert_eq!(
        fs::read_to_string(root.join("report.csv")).unwrap(),
        "previous report\n"
    );
    assert!(!root.join("report.md").exists());
    assert!(!root.join("report.patch").exists());
    // Filtering happens before aggregate admission, not before the separate
    // per-source native finding budget.
    let ignored = doctor(
        root,
        &[
            "--path",
            ".",
            "--ignore-rule",
            "P-ZERO-INCLUDE",
            "--strict",
            "--json",
            "--threads",
            "4",
        ],
    );
    assert!(ignored.status.success(), "{ignored:?}");
    let report: Value = serde_json::from_slice(&ignored.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    assert_eq!(report["scanned_files"], 21);
    // Even when all earlier good sources exceed the retention budget, a
    // later source error must not be masked by a completion-order race.
    fs::write(root.join("zz_invalid.rs"), [0xff]).unwrap();
    let serial = doctor(root, &["--path", ".", "--threads", "1", "--json"]);
    let parallel = doctor(root, &["--path", ".", "--threads", "4", "--json"]);
    assert_eq!(serial.status.code(), Some(2), "{serial:?}");
    assert_eq!(parallel.status.code(), Some(2), "{parallel:?}");
    assert_eq!(serial.stderr, parallel.stderr);
    assert!(serial.stdout.is_empty() && parallel.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&serial.stderr).contains("zz_invalid.rs"),
        "{serial:?}"
    );
}

#[test]
fn aggregate_report_budget_excludes_canceled_baseline_findings() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = format!("{}\n", "include!(\"local.rs\");".repeat(1000));
    for index in 0..7 {
        fs::write(root.join(format!("finding_{index:02}.rs")), &source).unwrap();
    }
    git(root, &["add", "--all"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for index in 0..7 {
        fs::write(
            root.join(format!("finding_{index:02}.rs")),
            format!("{source}\n"),
        )
        .unwrap();
    }
    for index in 0..14 {
        fs::write(root.join(format!("clean_{index:02}.rs")), "fn clean() {}\n").unwrap();
    }
    let flags = ["--changed", "--only-new", "--strict", "--json"];
    let serial = doctor(root, &[&flags[..], &["--threads", "1"]].concat());
    let parallel = doctor(root, &[&flags[..], &["--threads", "4"]].concat());
    assert!(serial.status.success(), "{serial:?}");
    assert!(parallel.status.success(), "{parallel:?}");
    assert_eq!(serial.stdout, parallel.stdout);
    let report: Value = serde_json::from_slice(&parallel.stdout).unwrap();
    assert_eq!(report["baseline"]["existing_findings"], 7000);
    assert_eq!(report["total_findings"], 0);
    assert_eq!(report["scanned_files"], 21);
}

#[test]
fn native_evidence_budget_rejects_overflow_before_any_partial_report() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = root.join("amplified.rs");
    fs::write(
        &source,
        format!("{}\n", "include!(\"local.rs\");".repeat(2000)),
    )
    .unwrap();
    for index in 0..20 {
        fs::write(root.join(format!("clean_{index}.rs")), "fn clean() {}\n").unwrap();
    }
    fs::write(root.join("report.csv"), "preserve previous report\n").unwrap();
    let args = [
        "--path",
        ".",
        "--json",
        "--csv",
        "report.csv",
        "--markdown-report",
        "report.md",
        "--patch",
        "report.patch",
    ];
    let serial = doctor(root, &[&args[..], &["--threads", "1"]].concat());
    let parallel = doctor(root, &[&args[..], &["--threads", "4", "--strict"]].concat());
    for output in [&serial, &parallel] {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("amplified.rs (current): line 1: native finding evidence exceeds 33554432 byte budget"), "{output:?}");
    }
    assert_eq!(serial.stderr, parallel.stderr);
    assert_eq!(
        fs::read_to_string(root.join("report.csv")).unwrap(),
        "preserve previous report\n"
    );
    for output in ["report.md", "report.patch"] {
        assert!(!root.join(output).exists());
    }
    let summary = doctor(root, &["--path", "amplified.rs", "--summary-only"]);
    assert_eq!(summary.status.code(), Some(2), "{summary:?}");
    assert!(summary.stdout.is_empty(), "{summary:?}");
}

#[test]
fn native_evidence_budget_rejects_staged_and_baseline_snapshots() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let path = root.join("source.rs");
    fs::write(
        &path,
        format!("{}\n", "include!(\"local.rs\");".repeat(2000)),
    )
    .unwrap();
    git(root, &["add", "--", "source.rs"]);
    fs::write(&path, "fn clean() {}\n").unwrap();
    let staged = doctor(root, &["--staged", "--json"]);
    assert_eq!(staged.status.code(), Some(2), "{staged:?}");
    assert!(staged.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&staged.stderr)
            .contains("source.rs (current): line 1: native finding evidence exceeds")
    );
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    let baseline = doctor(root, &["--changed", "--only-new", "--json"]);
    assert_eq!(baseline.status.code(), Some(2), "{baseline:?}");
    assert!(baseline.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&baseline.stderr)
            .contains("source.rs (baseline): line 1: native finding evidence exceeds")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "fn clean() {}\n");
}

#[test]
fn oversized_inputs_preserve_other_findings_and_mark_lexical_skip() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let huge = format!(
        "include!(\"not-scanned.rs\");\n//{}",
        "x".repeat(2 * 1024 * 1024)
    );
    fs::write(root.join("a-large.rs"), &huge).unwrap();
    fs::write(root.join("b-lines.rs"), "\n".repeat(65_536)).unwrap();
    fs::write(root.join("c-small.rs"), "include!(\"local.rs\");").unwrap();
    for index in 0..20 {
        fs::write(root.join(format!("clean_{index}.rs")), "fn clean() {}").unwrap();
    }
    let normal = doctor(root, &["--path", ".", "--json", "--threads", "1"]);
    assert!(normal.status.success(), "{normal:?}");
    let strict = doctor(
        root,
        &["--path", ".", "--json", "--threads", "4", "--strict"],
    );
    assert_eq!(strict.status.code(), Some(2), "{strict:?}");
    assert_eq!(normal.stdout, strict.stdout);
    let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
    assert_eq!(report["scanned_files"], 23);
    let errors = report["ast_parse_failures"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(
        errors
            .iter()
            .all(|error| error["lexical_skipped"] == true && error["baseline"] == false)
    );
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("2097152 byte limit")
    );
    assert!(
        errors[1]["message"]
            .as_str()
            .unwrap()
            .contains("65536 line limit")
    );
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["file"], "c-small.rs");
    assert_eq!(fs::read_to_string(root.join("a-large.rs")).unwrap(), huge);
}

#[test]
fn packed_git_delta_reads_preserve_snapshot_and_hotspots_reports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    git(root, &["config", "core.deltaBaseCacheLimit", "96m"]);
    let mut seed = 1u64;
    let body: String = (0..1024)
        .map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            format!("// {seed:016x}\n")
        })
        .collect();
    let source = |index| format!("// variant {index}\n{body}include!(\"existing.rs\");\n");
    let commit = |message| {
        git(
            root,
            &[
                "-c",
                "user.name=Doctor",
                "-c",
                "user.email=doctor@example.invalid",
                "commit",
                "-qm",
                message,
            ],
        );
    };
    for index in 0..24 {
        fs::write(root.join(format!("source_{index:02}.rs")), source(index)).unwrap();
    }
    git(root, &["add", "--all"]);
    commit("baseline");
    for index in 0..24 {
        fs::write(
            root.join(format!("source_{index:02}.rs")),
            format!("{}include!(\"added.rs\");\n", source(index)),
        )
        .unwrap();
    }
    git(root, &["add", "--all"]);
    let cases: &[&[&str]] = &[
        &["--staged", "--json", "--threads", "1"],
        &["--staged", "--json", "--threads", "4"],
        &["--diff", "HEAD", "--only-new", "--json", "--threads", "1"],
        &["--diff", "HEAD", "--only-new", "--json", "--threads", "4"],
        &["hotspots", "--staged", "--json"],
    ];
    let loose: Vec<_> = cases
        .iter()
        .map(|args| {
            let output = doctor(root, args);
            assert!(output.status.success(), "{output:?}");
            output.stdout
        })
        .collect();
    assert_eq!(loose[0], loose[1]);
    assert_eq!(loose[2], loose[3]);
    let delta: Value = serde_json::from_slice(&loose[2]).unwrap();
    assert_eq!(delta["scanned_files"], 24);
    assert_eq!(delta["baseline"]["existing_findings"], 24);
    assert_eq!(delta["total_findings"], 24);

    // Both versions must be reachable while packing. A soft reset then
    // restores the exact staged/working comparison to the first commit.
    commit("current");
    git(root, &["repack", "-adf", "--window=24", "--depth=20"]);
    let has_delta = fs::read_dir(root.join(".git/objects/pack"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "idx"))
        .any(|path| {
            let verified = command(root, "git", &["verify-pack", "-v", path.to_str().unwrap()]);
            assert!(verified.status.success(), "{verified:?}");
            String::from_utf8(verified.stdout)
                .unwrap()
                .lines()
                .any(|line| {
                    let fields: Vec<_> = line.split_ascii_whitespace().collect();
                    fields.len() == 7 && fields[1] == "blob"
                })
        });
    assert!(has_delta, "fixture must exercise packed delta objects");
    git(root, &["reset", "--soft", "HEAD^"]);
    for (args, expected) in cases.iter().zip(loose) {
        let output = doctor(root, args);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected, "{args:?}");
    }
    let config = command(
        root,
        "git",
        &["config", "--get", "core.deltaBaseCacheLimit"],
    );
    assert!(config.status.success(), "{config:?}");
    assert_eq!(String::from_utf8(config.stdout).unwrap().trim(), "96m");
}

#[test]
fn oversized_git_blob_does_not_poison_following_index_or_baseline_reads() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let huge = format!("//{}", "x".repeat(2 * 1024 * 1024));
    fs::write(root.join("a-large.rs"), &huge).unwrap();
    fs::write(root.join("b-small.rs"), "include!(\"local.rs\");").unwrap();
    git(root, &["add", "a-large.rs", "b-small.rs"]);
    fs::write(root.join("a-large.rs"), "fn clean() {}").unwrap();
    let staged = doctor(root, &["--staged", "--strict", "--json"]);
    assert_eq!(staged.status.code(), Some(2), "{staged:?}");
    let report: Value = serde_json::from_slice(&staged.stdout).unwrap();
    assert_eq!(report["ast_parse_failures"][0]["file"], "a-large.rs");
    assert_eq!(report["ast_parse_failures"][0]["baseline"], false);
    assert_eq!(report["ast_parse_failures"][0]["lexical_skipped"], true);
    assert_eq!(report["findings"][0]["file"], "b-small.rs");
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "snapshot",
        ],
    );
    fs::write(
        root.join("b-small.rs"),
        "include!(\"local.rs\");\ninclude!(\"new.rs\");",
    )
    .unwrap();
    let delta = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(delta.status.code(), Some(2), "{delta:?}");
    let report: Value = serde_json::from_slice(&delta.stdout).unwrap();
    assert_eq!(report["ast_parse_failures"][0]["file"], "a-large.rs");
    assert_eq!(report["ast_parse_failures"][0]["baseline"], true);
    assert_eq!(report["ast_parse_failures"][0]["lexical_skipped"], true);
    assert_eq!(report["baseline"]["existing_findings"], 1);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["file"], "b-small.rs");
}

#[test]
fn cargo_diagnostics_fail_closed_for_unadmitted_source() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let line = "pub fn check() {}";
    fs::write(
        root.join("large.rs"),
        format!("{line}\n//{}", "x".repeat(2 * 1024 * 1024)),
    )
    .unwrap();
    fs::write(root.join("small.rs"), line).unwrap();
    let messages = [
        compiler_message("let_underscore_lock", Path::new("large.rs"), 1, 1, line),
        compiler_message("let_underscore_lock", Path::new("small.rs"), 1, 1, line),
    ];
    write_cargo_capture(&root.join("cargo.jsonl"), &messages, Some(true));
    let output = doctor(
        root,
        &[
            "--path",
            ".",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ast_parse_failures"][0]["file"], "large.rs");
    assert_eq!(report["ast_parse_failures"][0]["lexical_skipped"], true);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["file"], "small.rs");
    assert_eq!(report["findings"][0]["evidence"]["kind"], "rustc");
}

#[test]
fn oversized_manifest_cannot_establish_dependency_context() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "fn clean() {}").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!("#{}", "x".repeat(1024 * 1024)),
    )
    .unwrap();
    let working = doctor(root, &["--path", "src/lib.rs", "--json", "--strict"]);
    assert_eq!(working.status.code(), Some(2), "{working:?}");
    assert!(String::from_utf8_lossy(&working.stderr).contains("1048576 byte limit"));
    git(root, &["add", "Cargo.toml", "src/lib.rs"]);
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"small\"\nversion = \"0.1.0\"",
    )
    .unwrap();
    let staged = doctor(root, &["--staged", "--json", "--strict"]);
    assert_eq!(staged.status.code(), Some(2), "{staged:?}");
    assert!(String::from_utf8_lossy(&staged.stderr).contains("1048576 byte limit"));
}

#[test]
fn manifest_context_budget_covers_current_and_baseline_before_report_output() {
    use std::fmt::Write;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let mut manifest = "[dev-dependencies]\n".to_owned();
    let suffix = "x".repeat(188);
    for i in 0..4800 {
        writeln!(manifest, "dep_{i:05}_{suffix} = \"1\"").unwrap();
    }
    assert!(manifest.len() < 1024 * 1024);
    for i in 0..18 {
        let path = root.join(format!("crate_{i:02}"));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("Cargo.toml"), &manifest).unwrap();
        fs::write(path.join("source.rs"), "fn clean() {}\n").unwrap();
    }
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for i in 0..18 {
        fs::write(
            root.join(format!("crate_{i:02}/source.rs")),
            "fn clean() {}\n\n",
        )
        .unwrap();
    }
    // Each snapshot independently fits; only combined contexts exceed the
    // cache limit. The current-only selection must remain fully admitted.
    let working = doctor(root, &["--changed", "--strict", "--json"]);
    assert!(working.status.success(), "{working:?}");
    let report: Value = serde_json::from_slice(&working.stdout).unwrap();
    assert_eq!(report["scanned_files"], 18);
    assert_eq!(report["total_findings"], 0);
    let csv = root.join("report.csv");
    fs::write(&csv, "previous report\n").unwrap();
    let args = [
        "--changed",
        "--only-new",
        "--strict",
        "--json",
        "--csv",
        "report.csv",
        "--markdown-report",
        "report.md",
    ];
    let output = doctor(root, &args);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("manifest context exceeds 33554432 byte budget")
    );
    assert_eq!(fs::read_to_string(csv).unwrap(), "previous report\n");
    assert!(!root.join("report.md").exists());

    // The same aggregate admission also guards the index-only entry point.
    for i in 18..36 {
        let path = root.join(format!("crate_{i:02}"));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("Cargo.toml"), &manifest).unwrap();
        fs::write(path.join("source.rs"), "fn clean() {}\n").unwrap();
    }
    git(root, &["add", "--", "crate_*"]);
    let staged = doctor(root, &["--staged", "--strict", "--summary-only"]);
    assert_eq!(staged.status.code(), Some(2), "{staged:?}");
    assert!(staged.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&staged.stderr)
            .contains("manifest context exceeds 33554432 byte budget")
    );
}

#[test]
fn incomplete_baseline_ast_cannot_pass_a_new_findings_gate() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    fs::write(root.join("source.rs"), "fn broken(").unwrap();
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    fs::write(root.join("source.rs"), "fn clean() {}\n").unwrap();
    let output = doctor(
        root,
        &["--diff", "HEAD", "--only-new", "--strict", "--json"],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    assert_eq!(report["ast_parse_failures"][0]["file"], "source.rs");
    assert_eq!(report["ast_parse_failures"][0]["baseline"], true);
}

#[test]
fn report_groups_do_not_mislabel_mixed_severity_for_one_pattern() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("source.rs"),
        "fn convert(items: &[u8]) {\n    let a = u64::try_from(items.len()).unwrap();\n    let b = u32::try_from(items.len()).unwrap();\n}\n",
    ).unwrap();
    let output = doctor(
        root,
        &["--path", "source.rs", "--markdown-report", "report.md"],
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let markdown = fs::read_to_string(root.join("report.md")).unwrap();
    for severity in ["P1-HIGH", "P2-MEDIUM"] {
        assert!(stdout.contains(&format!("[{severity}] P-TRY-FROM-LEN-PANIC:")));
        assert!(markdown.contains(&format!("`[{severity}]` P-TRY-FROM-LEN-PANIC:")));
    }
}

#[test]
fn parallel_only_new_preserves_baseline_counts_filters_and_patch_bytes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    for number in 0..24 {
        fs::write(
            root.join(format!("file-{number:02}.rs")),
            "include!(\"existing.rs\");\n",
        )
        .unwrap();
    }
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    for number in 0..24 {
        fs::write(
            root.join(format!("file-{number:02}.rs")),
            if number % 2 == 0 {
                "\ninclude!(\"existing.rs\");\ninclude!(\"new.rs\");\n"
            } else {
                "\ninclude!(\"existing.rs\");\nfn unwrap_value(v: Option<u8>) { v.unwrap(); }\n"
            },
        )
        .unwrap();
    }

    let run = |threads, patch| {
        doctor(
            root,
            &[
                "--diff",
                "HEAD",
                "--only-new",
                "--confidence",
                "high",
                "--threads",
                threads,
                "--json",
                "--patch",
                patch,
            ],
        )
    };
    let serial = run("1", "serial.patch");
    let parallel = run("4", "parallel.patch");
    assert!(serial.status.success(), "{serial:?}");
    assert!(parallel.status.success(), "{parallel:?}");
    assert_eq!(serial.stdout, parallel.stdout);
    let report: Value = serde_json::from_slice(&serial.stdout).unwrap();
    assert_eq!(report["baseline"]["existing_findings"], 24);
    assert_eq!(report["total_findings"], 12);
    let patch = fs::read_to_string(root.join("serial.patch")).unwrap();
    assert_eq!(
        patch,
        fs::read_to_string(root.join("parallel.patch")).unwrap()
    );
    assert_eq!(patch.matches("REMEDIATION (P-ZERO-INCLUDE").count(), 12);
    assert!(!patch.contains("file-01.rs"));
    git(root, &["apply", "--check", "serial.patch"]);
}

#[test]
#[ignore = "manual release-mode timing, not a CI threshold"]
#[expect(clippy::print_stderr, reason = "Manual benchmark emits elapsed time")]
fn benchmark_parallel_hygiene() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    // Many independent files, predictable findings, and enough work to exercise workers.
    let source = (0..64)
        .map(|index| format!("fn run_{index}(v: Option<u8>) {{ let _ = v.unwrap(); }}\n"))
        .collect::<String>();
    for index in 0..128 {
        fs::write(root.join(format!("file-{index:03}.rs")), &source).unwrap();
    }
    let mut reference = None;
    for threads in ["1", "2", "4"] {
        for iteration in 1..=3 {
            let start = std::time::Instant::now();
            let output = doctor(root, &["--path", ".", "--threads", threads, "--json"]);
            let elapsed = start.elapsed();
            assert!(output.status.success(), "{output:?}");
            if let Some(expected) = &reference {
                assert_eq!(&output.stdout, expected);
            } else {
                reference = Some(output.stdout);
            }
            eprintln!(
                "threads={threads} iteration={iteration} files=128 functions=8192 elapsed_ms={}",
                elapsed.as_millis()
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn report_outputs_reject_hard_links_and_dangling_symlinks_before_writing() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let original = b"include!(\"local.rs\");\n";
    fs::write(root.join("source.rs"), original).unwrap();
    fs::hard_link(root.join("source.rs"), root.join("alias.csv")).unwrap();
    let output = doctor(root, &["--path", "source.rs", "--csv", "alias.csv"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read(root.join("source.rs")).unwrap(), original);

    std::os::unix::fs::symlink(root.join("missing"), root.join("dangling.md")).unwrap();
    let output = doctor(
        root,
        &[
            "--path",
            "source.rs",
            "--csv",
            "clean.csv",
            "--markdown-report",
            "dangling.md",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(!root.join("clean.csv").exists());
    assert!(!root.join("missing").exists());
}

#[cfg(unix)]
#[test]
fn markdown_escapes_unusual_source_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let name = "pipe|tick`\n\t\u{202e}line.rs";
    fs::write(root.join(name), "include!(\"local.rs\");\n").unwrap();
    let output = doctor(
        root,
        &["--path", name, "--json", "--markdown-report", "out.md"],
    );
    assert!(output.status.success(), "{output:?}");
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["findings"][0]["file"], name);
    let markdown = fs::read_to_string(root.join("out.md")).unwrap();
    assert!(markdown.contains("`pipe\\|tick'\\n\\t\\u{202e}line.rs:1`"));
    assert!(!markdown.contains(name));
    for control in ['\t', '\u{202e}'] {
        assert!(!markdown.contains(control));
    }
    let output = doctor(root, &["--path", name]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("pipe|tick`\\n\\t\\u{202e}line.rs"));
    assert!(!text.contains('\u{202e}'));
}

#[test]
fn shifted_sync_guard_baseline_preserves_cause_but_not_a_different_guard() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = "async fn run() {\n    let first = a.lock();\n    let second = b.lock();\n    remote().await;\n}\n";
    fs::write(root.join("source.rs"), source).unwrap();
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );
    let shifted = format!("\n\n{source}");
    fs::write(root.join("source.rs"), &shifted).unwrap();
    let output = doctor(root, &["--diff", "HEAD", "--only-new", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["baseline"]["existing_findings"].as_u64().unwrap() >= 2);
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["pattern_id"] != "P-SYNC-LOCK-AWAIT")
    );

    fs::write(
        root.join("source.rs"),
        shifted.replace("let second", "let changed"),
    )
    .unwrap();
    let output = doctor(root, &["--diff", "HEAD", "--only-new", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let guards: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["pattern_id"] == "P-SYNC-LOCK-AWAIT")
        .collect();
    assert_eq!(guards.len(), 1);
    assert!(
        guards[0]["message"]
            .as_str()
            .unwrap()
            .contains("'changed' from line 5")
    );
}

#[test]
fn migrated_rule_baseline_preserves_shifted_identity_and_added_occurrences() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = r#"fn first(db: Db, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
    validate(input);
}
"#;
    fs::write(root.join("source.rs"), source).unwrap();
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ],
    );

    let rules = ["P-RAW-SQL-INTERP", "P-RUST-IGNORED-VALIDATION-RESULT"];
    let shifted = format!("\n// Shifted without changing the finding.\n{source}");
    fs::write(root.join("source.rs"), &shifted).unwrap();
    let unchanged = doctor(
        root,
        &[
            "hygiene",
            "--diff",
            "HEAD",
            "--only-new",
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(unchanged.status.success(), "{unchanged:?}");
    let unchanged_report: Value = serde_json::from_slice(&unchanged.stdout).unwrap();
    assert_eq!(unchanged_report["total_findings"], 0);
    assert!(
        unchanged_report["baseline"]["existing_findings"]
            .as_u64()
            .unwrap()
            >= 2
    );

    // Add one more occurrence of each rule, with exactly the same source
    // line content. Each baseline occurrence may offset at most one finding.
    let duplicated = format!("{shifted}\n{}", source.replace("fn first(", "fn second("));
    fs::write(root.join("source.rs"), duplicated).unwrap();
    let full = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "source.rs",
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(full.status.success(), "{full:?}");
    let full_report: Value = serde_json::from_slice(&full.stdout).unwrap();
    let full_findings = full_report["findings"].as_array().unwrap();
    for rule in rules {
        assert_eq!(
            full_findings
                .iter()
                .filter(|finding| finding["pattern_id"] == rule)
                .count(),
            2,
            "{rule}: {full_report}"
        );
    }

    let args = [
        "hygiene",
        "--diff",
        "HEAD",
        "--only-new",
        "--include-contract-review",
        "--json",
        "--csv",
        "new.csv",
        "--markdown-report",
        "new.md",
    ];
    let added = doctor(root, &args);
    // Contract review keeps both historical evidence streams without gating.
    assert_eq!(added.status.code(), Some(0), "{added:?}");
    let report: Value = serde_json::from_slice(&added.stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    for (rule, evidence) in [(rules[0], "lexical"), (rules[1], "ast")] {
        let matches: Vec<_> = findings
            .iter()
            .filter(|finding| finding["pattern_id"] == rule)
            .collect();
        assert_eq!(matches.len(), 1, "{rule}: {report}");
        assert_eq!(matches[0]["evidence"]["kind"], evidence);
        assert_eq!(matches[0]["file"], "source.rs");
    }
    assert_eq!(
        report["baseline"]["existing_findings"],
        unchanged_report["baseline"]["existing_findings"]
    );
    let mut csv = csv::Reader::from_path(root.join("new.csv")).unwrap();
    assert_eq!(csv.records().count(), findings.len());
    let markdown = fs::read_to_string(root.join("new.md")).unwrap();
    for rule in rules {
        assert!(markdown.contains(rule), "{rule} missing from Markdown");
    }
    let repeated = doctor(root, &args);
    assert_eq!(repeated.status.code(), Some(0));
    assert_eq!(repeated.stdout, added.stdout);
}

#[test]
fn pagination_review_reports_owner_evidence_without_changing_hygiene() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let path = "crates/modules/rustok-payment/src/services/payment.rs";
    let dto = "crates/modules/rustok-payment/ports/src/dto.rs";
    let request = [
        "pagination-review",
        "--path",
        path,
        "--owner",
        "PaymentService::list_collections",
        "--input",
        "input:ListPaymentCollectionsInput",
        "--dto",
        dto,
        "--json",
    ];
    let output = doctor(&repo, &request);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "review-candidate");
    assert_eq!(report["source"], path);
    assert_eq!(report["dto_source"], dto);
    assert_eq!(report["input_type"], "ListPaymentCollectionsInput");
    let candidate = &report["candidate"];
    assert_eq!(candidate["page_factor"]["max"], (u64::MAX - 1).to_string());
    assert_eq!(candidate["page_size_factor"]["max"], "100");
    let start = candidate["start_byte"].as_u64().unwrap() as usize;
    let end = candidate["end_byte"].as_u64().unwrap() as usize;
    let source = fs::read_to_string(repo.join(path)).unwrap();
    assert_eq!(&source[start..end], "(page.saturating_sub(1)) * per_page");
    let legacy = doctor(&repo, &["hygiene", "--path", path, "--json"]);
    assert_eq!(legacy.status.code(), Some(0), "{legacy:?}");
    let legacy: Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert!(legacy["candidate"].is_null());
    assert!(
        legacy["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["line"] != candidate["line"])
    );
}

#[test]
fn pagination_review_keeps_bounded_and_unaudited_sources_distinct() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = r#"
struct Page { page: u64, per_page: u64 }
impl Page {
    fn offset(&self) -> u64 { self.page.min(10_000).saturating_sub(1) * self.per_page.min(100) }
}
"#;
    let path = root.join("page.rs");
    fs::write(&path, source).unwrap();
    let request = [
        "pagination-review",
        "--path",
        "page.rs",
        "--owner",
        "Page::offset",
        "--json",
    ];
    let output = doctor(root, &request);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "no-candidate");
    assert!(report["candidate"].is_null());
    assert!(
        report["scope"]
            .as_str()
            .unwrap()
            .contains("not Rust type resolution")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), source);

    fs::write(&path, source.replace("page: u64", "page: Custom")).unwrap();
    let output = doctor(root, &request);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("unavailable primitive DTO fields"));
    assert!(output.stdout.is_empty());
}

#[test]
fn pagination_review_rejects_writes_and_out_of_scope_source_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("huge.rs"), vec![b' '; 512 * 1024 + 1]).unwrap();
    for args in [
        &[
            "pagination-review",
            "--path",
            "../outside.rs",
            "--owner",
            "Page::offset",
        ][..],
        &[
            "pagination-review",
            "--path",
            "huge.rs",
            "--owner",
            "Page::offset",
        ],
        &[
            "pagination-review",
            "--path",
            "page.rs",
            "--owner",
            "Page::offset",
            "--input",
            "input:Page",
        ],
        &[
            "pagination-review",
            "--path",
            "page.rs",
            "--owner",
            "Page::offset",
            "--strict",
        ],
        &[
            "pagination-review",
            "--path",
            "page.rs",
            "--owner",
            "Page::offset",
            "--patch",
            "unwanted.patch",
        ],
    ] {
        let output = doctor(root, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    assert!(!root.join("unwanted.patch").exists());
}

#[test]
fn code_quality_baseline_ignores_contract_review_occurrences() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "--template="]);
    let source = "include!(\"handwritten.rs\");\nfn first(v: i32) {\n    validate(v);\n}\n";
    fs::write(root.join("source.rs"), source).unwrap();
    git(root, &["add", "source.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Doctor Test",
            "-c",
            "user.email=doctor@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    fs::write(
        root.join("source.rs"),
        format!("{source}\nfn second(v: i32) {{\n    validate(v);\n}}\n"),
    )
    .unwrap();
    let request = ["hygiene", "--diff", "HEAD", "--only-new", "--json"];
    let result = doctor(root, &request);
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["scope"], "code_quality");
    assert_eq!(report["baseline"]["existing_findings"], 1);
    assert_eq!(report["total_findings"], 0);

    let result = doctor(
        root,
        &[&request[..], &["--include-contract-review"]].concat(),
    );
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["scope"], "including_contract_review");
    assert_eq!(report["baseline"]["existing_findings"], 2);
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-RUST-IGNORED-VALIDATION-RESULT"
    );
}

#[test]
fn contract_review_cannot_drive_gates_annotations_or_patches() {
    let dir = TempDir::new().unwrap();
    for flags in [
        &["--strict"][..],
        &["--fail-on", "P1"],
        &["--patch", "review.patch"],
        &["--suggest-fixes"],
        &["--github-annotations"],
    ] {
        let options = [&["hygiene", "--include-contract-review"][..], flags].concat();
        let result = doctor(dir.path(), &options);
        assert_eq!(result.status.code(), Some(2), "{options:?}: {result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("advisory only"));
    }
    assert!(!dir.path().join("review.patch").exists());
    let result = doctor(dir.path(), &["hotspots", "--include-contract-review"]);
    assert_eq!(result.status.code(), Some(2), "{result:?}");
}

#[test]
fn rbac_scope_invalidity_fallback_is_opt_in_contract_review() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/services/rbac_service.rs";
    fs::create_dir_all(root.join("apps/server/src/services")).unwrap();
    fs::write(
        root.join(path),
        r#"use super::rbac_request_scope::permissions_for;
use super::rbac_runtime::authorize_request;
impl RbacService {
    pub async fn has_permission(db: &Db, tenant: &Id, actor: &Id) -> Result<bool> {
        if let Some(permissions) = permissions_for(tenant, actor) {
            return Ok(permissions);
        }
        let outcome = authorize_request(db, tenant, actor, Check::Single).await?;
        Ok(outcome)
    }
}
"#,
    )
    .unwrap();
    let output = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        !report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["pattern_id"] == "P-RBAC-SCOPE-INVALIDITY-FALLBACK")
    );
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "including_contract_review");
    assert_eq!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["pattern_id"] == "P-RBAC-SCOPE-INVALIDITY-FALLBACK")
            .count(),
        1
    );
}

#[test]
fn tenant_cache_payload_identity_is_opt_in_contract_review() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/middleware/tenant.rs";
    fs::create_dir_all(root.join("apps/server/src/middleware")).unwrap();
    fs::write(root.join(path), r#"use crate::context::TenantContext;
struct CachedTenantContext;
impl TenantCacheInfrastructure {
    async fn get_or_load_with_coalescing(&self, cache_key: &str, loader: F) -> Result<TenantContext> {
        let result = self.cache_service.load_enveloped_or_fill(
            backend, cache_key, TENANT_CONTEXT_SCHEMA_VERSION, policy,
            || async move {
                let context = loader().await?;
                let cached = CachedTenantContext::from(context);
                CacheEnvelope::new(TENANT_CONTEXT_SCHEMA_VERSION, now, cached)
            },
        ).await?;
        Ok(TenantContext::from(result.value))
    }
}
"#).unwrap();
    let output = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        !report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["pattern_id"] == "P-TENANT-CACHE-PAYLOAD-IDENTITY")
    );
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "including_contract_review");
    assert_eq!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["pattern_id"] == "P-TENANT-CACHE-PAYLOAD-IDENTITY")
            .count(),
        2
    );
}

#[test]
fn channel_auth_fact_tenant_binding_is_opt_in_contract_review() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/middleware/channel.rs";
    fs::create_dir_all(root.join("apps/server/src/middleware")).unwrap();
    fs::write(root.join(path), r#"fn build_request_facts(tenant_id: Uuid, headers: &Headers, query: Query, peer: Ip, settings: &Settings, extensions: &Extensions) -> Result<Facts> {
    let oauth_app_id = extensions.get::<crate::extractors::auth::HttpUserAdmission>()
        .and_then(|admission| admission.current_user())
        .and_then(|user| user.oauth_app_id());
    build_request_facts_for_context(tenant_id, headers, query, peer, settings, oauth_app_id, locales)
}
"#).unwrap();
    let output = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        !report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["pattern_id"] == "P-CHANNEL-AUTH-FACT-TENANT-BINDING")
    );
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "including_contract_review");
    assert_eq!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["pattern_id"] == "P-CHANNEL-AUTH-FACT-TENANT-BINDING")
            .count(),
        2
    );
}

#[test]
fn tenant_transport_guard_security_projection_retains_other_tenant_candidates() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/service.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join(path),
        r#"fn check(request: &rustok_api::RequestContext, tenant_id: uuid::Uuid) -> Result<()> {
    if request.tenant_id != tenant_id { return Err(Error::Forbidden); }
    let row = load();
    if row.tenant_id != tenant_id { return Err(Error::Forbidden); }
    Ok(())
}
fn fallback(tenant: Option<uuid::Uuid>) -> uuid::Uuid {
    tenant.unwrap_or(uuid::Uuid::nil())
}
"#,
    )
    .unwrap();
    let strict = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(strict.status.success(), "{strict:?}");
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let mut lines: Vec<_> = data["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["pattern_id"] == "P-TENANT-FALLBACK-LEAK")
        .map(|f| f["line"].as_u64().unwrap())
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [4, 8]);
}

#[test]
fn security_projection_redacts_and_preserves_independent_scope() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let source = r#"fn insecure() {
    let token = "SYNTHETIC_SECURITY_TEST_SECRET"; reqwest::Client::builder().danger_accept_invalid_certs(true);
    let _ = unsafe { 42 };
}
fn admission(scope: PermissionScope) -> bool {
    match scope { PermissionScope::None => true, _ => false }
}
"#;
    fs::write(root.join("test-source.rs"), source).unwrap();
    let output = doctor(
        root,
        &[
            "hygiene",
            "--path",
            "test-source.rs",
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let inclusive: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("SYNTHETIC_SECURITY_TEST_SECRET"));
    let output = doctor(
        root,
        &[
            "security",
            "--path",
            "test-source.rs",
            "--json",
            "--csv",
            "security.csv",
            "--markdown-report",
            "security.md",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "security_review");
    assert!(inclusive.get("security_rules").is_none());
    let rules = report["security_rules"].as_object().unwrap();
    assert_eq!(rules.len(), 2);
    for id in ["P-TLS-DANGER-BYPASS", "P-FAIL-CLOSED"] {
        let profile = rustok_doctor::security_profile(id).unwrap();
        assert_eq!(rules[id], serde_json::to_value(profile).unwrap());
        assert_eq!(rules[id]["evidence_level"], "potential_vulnerability");
    }
    let expected = inclusive["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| rustok_doctor::security_family(o["pattern_id"].as_str().unwrap()).is_some())
        .map(|o| {
            (
                o["pattern_id"].clone(),
                o["line"].clone(),
                o["severity"].clone(),
                o["confidence"].clone(),
                o["evidence"].clone(),
            )
        })
        .collect::<Vec<_>>();
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2, "{report}");
    assert_eq!(
        findings
            .iter()
            .map(|o| (
                o["pattern_id"].clone(),
                o["line"].clone(),
                o["severity"].clone(),
                o["confidence"].clone(),
                o["evidence"].clone()
            ))
            .collect::<Vec<_>>(),
        expected
    );
    assert!(
        findings
            .iter()
            .any(|o| o["pattern_id"] == "P-TLS-DANGER-BYPASS")
    );
    assert!(findings.iter().any(|o| o["pattern_id"] == "P-FAIL-CLOSED"));
    assert!(findings.iter().all(|o| o["suggested_fix"].is_null()
        && o["content"] == "[source evidence omitted in security review]"));
    for output in [
        String::from_utf8(output.stdout).unwrap(),
        fs::read_to_string(root.join("security.csv")).unwrap(),
        fs::read_to_string(root.join("security.md")).unwrap(),
        String::from_utf8(doctor(root, &["security", "--path", "test-source.rs"]).stdout).unwrap(),
    ] {
        assert!(
            !output.contains("SYNTHETIC_SECURITY_TEST_SECRET"),
            "{output}"
        );
        assert!(output.contains("P-TLS-DANGER-BYPASS"), "{output}");
        assert!(
            output.contains("potential_vulnerability")
                || output.contains(r"potential\_vulnerability"),
            "{output}"
        );
        assert!(
            output.contains("Verify actual client configuration"),
            "{output}"
        );
        assert!(
            output.contains("Inspect the caller decision contract"),
            "{output}"
        );
    }
    // Source heuristic/advisory findings do not become blocking by
    // choosing security strict.
    let strict = doctor(
        root,
        &["security", "--path", "test-source.rs", "--strict", "--json"],
    );
    assert!(strict.status.success(), "{strict:?}");

    let selected = doctor(
        root,
        &[
            "security",
            "--path",
            "test-source.rs",
            "--rule",
            "P-FAIL-CLOSED",
            "--json",
        ],
    );
    assert!(selected.status.success(), "{selected:?}");
    let selected: Value = serde_json::from_slice(&selected.stdout).unwrap();
    assert_eq!(selected["total_findings"], 1);
    assert_eq!(selected["findings"][0]["pattern_id"], "P-FAIL-CLOSED");
    assert_eq!(selected["security_rules"].as_object().unwrap().len(), 1);
    assert!(
        selected["security_rules"]
            .get("P-TLS-DANGER-BYPASS")
            .is_none()
    );
    let ignored = doctor(
        root,
        &[
            "security",
            "--path",
            "test-source.rs",
            "--ignore-rule",
            "P-FAIL-CLOSED",
            "--json",
        ],
    );
    assert!(ignored.status.success(), "{ignored:?}");
    let ignored: Value = serde_json::from_slice(&ignored.stdout).unwrap();
    assert_eq!(ignored["total_findings"], 1);
    assert!(ignored["security_rules"].get("P-FAIL-CLOSED").is_none());
    for args in [
        vec![
            "security",
            "--path",
            "test-source.rs",
            "--rule",
            "P-ZERO-INCLUDE",
        ],
        vec!["security", "--path", "test-source.rs", "--suggest-fixes"],
        vec![
            "security",
            "--path",
            "test-source.rs",
            "--github-annotations",
        ],
        vec![
            "security",
            "--path",
            "test-source.rs",
            "--patch",
            "no.patch",
        ],
        vec!["security", "hygiene"],
        vec!["security", "hotspots"],
    ] {
        let output = doctor(root, &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    assert!(!root.join("no.patch").exists());
    fs::write(root.join("clean.rs"), "fn harmless() {}").unwrap();
    let clean = doctor(
        root,
        &["security", "--path", "clean.rs", "--strict", "--json"],
    );
    assert!(clean.status.success(), "{clean:?}");
    let clean: Value = serde_json::from_slice(&clean.stdout).unwrap();
    assert_eq!(clean["total_findings"], 0);
    assert_eq!(clean["security_rules"], serde_json::json!({}));
    // An incomplete scan cannot be made green by filtering its findings.
    fs::write(
        root.join("incomplete.rs"),
        "fn broken(SYNTHETIC_SECURITY_TEST_SECRET {",
    )
    .unwrap();
    let incomplete = doctor(
        root,
        &["security", "--path", "incomplete.rs", "--strict", "--json"],
    );
    assert_eq!(incomplete.status.code(), Some(2), "{incomplete:?}");
    assert!(
        !String::from_utf8_lossy(&incomplete.stdout).contains("SYNTHETIC_SECURITY_TEST_SECRET")
    );
    let incomplete: Value = serde_json::from_slice(&incomplete.stdout).unwrap();
    assert_eq!(
        incomplete["ast_parse_failures"].as_array().unwrap().len(),
        1
    );
}

#[cfg(unix)]
#[test]
fn security_report_keeps_distinct_display_locations() {
    use std::collections::BTreeSet;

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for name in ["arc\nive.rs", r"arc\nive.rs", "=name.rs", "'=name.rs"] {
        fs::write(root.join(name), "fn incomplete(").unwrap();
    }
    let output = doctor(root, &["security", "--path", ".", "--strict", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let failures = report["ast_parse_failures"].as_array().unwrap();
    assert_eq!(failures.len(), 4);
    let paths = failures
        .iter()
        .map(|failure| failure["file"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        paths,
        BTreeSet::from([r"arc\nive.rs", r"arc\\nive.rs", "'=name.rs", r"\'=name.rs"])
    );
}

#[test]
fn security_projection_compiler_and_baseline_identity() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let line = "static mut SYNTHETIC_COMPILER_SECRET: u32 = 0;";
    fs::write(root.join("compiler.rs"), line).unwrap();
    let capture = root.join("cargo.jsonl");
    write_cargo_capture(
        &capture,
        &[
            compiler_message("static_mut_refs", Path::new("compiler.rs"), 1, 1, line),
            compiler_message("let_underscore_lock", Path::new("compiler.rs"), 1, 1, line),
        ],
        Some(true),
    );
    let output = doctor(
        root,
        &[
            "security",
            "--path",
            "compiler.rs",
            "--cargo-diagnostics",
            "cargo.jsonl",
            "--strict",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SYNTHETIC_COMPILER_SECRET"));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-RUST-STATIC-MUT-REFERENCE"
    );
    assert_eq!(report["findings"][0]["evidence"]["code"], "static_mut_refs");
    let profile = &report["security_rules"]["P-RUST-STATIC-MUT-REFERENCE"];
    assert_eq!(profile["evidence_level"], "review_candidate");
    assert!(profile["review"].as_str().unwrap().contains("aliasing"));

    git(root, &["init", "-q"]);
    let source = |token: &str| {
        format!(
            "fn operation() {{ let token = \"{token}\"; reqwest::Client::builder().danger_accept_invalid_certs(true); }}\n"
        )
    };
    fs::write(root.join("owner.rs"), source("SYNTHETIC_BASELINE_SECRET")).unwrap();
    git(root, &["add", "owner.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    fs::write(
        root.join("owner.rs"),
        format!("\n{}", source("SYNTHETIC_BASELINE_SECRET")),
    )
    .unwrap();
    let unchanged = doctor(
        root,
        &["security", "--diff", "HEAD", "--only-new", "--json"],
    );
    assert!(unchanged.status.success(), "{unchanged:?}");
    let unchanged: Value = serde_json::from_slice(&unchanged.stdout).unwrap();
    assert_eq!(unchanged["total_findings"], 0);
    assert_eq!(unchanged["security_rules"], serde_json::json!({}));
    assert_eq!(unchanged["baseline"]["existing_findings"], 1);
    fs::write(root.join("owner.rs"), source("SYNTHETIC_CHANGED_SECRET")).unwrap();
    let changed = doctor(
        root,
        &["security", "--diff", "HEAD", "--only-new", "--json"],
    );
    assert!(changed.status.success(), "{changed:?}");
    assert!(!String::from_utf8_lossy(&changed.stdout).contains("SYNTHETIC_CHANGED_SECRET"));
    let changed: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(changed["total_findings"], 1);
    assert_eq!(changed["baseline"]["existing_findings"], 0);
    git(root, &["add", "owner.rs"]);
    fs::write(root.join("owner.rs"), "fn harmless() {}\n").unwrap();
    let staged = doctor(root, &["security", "--staged", "--json"]);
    assert!(staged.status.success(), "{staged:?}");
    let staged: Value = serde_json::from_slice(&staged.stdout).unwrap();
    assert_eq!(staged["total_findings"], 1);
    let working = doctor(root, &["security", "--changed", "--only-new", "--json"]);
    assert!(working.status.success(), "{working:?}");
    let working: Value = serde_json::from_slice(&working.stdout).unwrap();
    assert_eq!(working["total_findings"], 0);

    fs::write(
        root.join("bad.jsonl"),
        "{\"reason\":\"compiler-message\",\"message\":\"SYNTHETIC_CAPTURE_SECRET\"}\n",
    )
    .unwrap();
    let invalid = doctor(
        root,
        &[
            "security",
            "--path",
            "compiler.rs",
            "--cargo-diagnostics",
            "bad.jsonl",
            "--json",
        ],
    );
    assert_eq!(invalid.status.code(), Some(2), "{invalid:?}");
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("SYNTHETIC_CAPTURE_SECRET"));
}

#[test]
fn security_coverage_lists_only_explicit_executable_categories() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let output = doctor(&root, &["coverage", "--security", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scope"], "security_review");
    for id in [
        "P-RBAC-SCOPE-INVALIDITY-FALLBACK",
        "P-TENANT-CACHE-PAYLOAD-IDENTITY",
        "P-CHANNEL-AUTH-FACT-TENANT-BINDING",
    ] {
        assert_eq!(report["patterns"][id]["family"], "authorization");
        assert_eq!(report["patterns"][id]["contract_review"], true);
    }
    assert_eq!(
        report["patterns"]["P-RUST-STATIC-MUT-REFERENCE"]["coverage"],
        "compiler"
    );
    assert_eq!(
        report["patterns"]["P-RUST-STATIC-MUT-REFERENCE"]["family"],
        "memory_safety"
    );
    assert!(report["patterns"]["P-ZERO-INCLUDE"].is_null());
    assert!(rustok_doctor::security_profile("P-ZERO-INCLUDE").is_none());
    let mut levels = std::collections::BTreeSet::new();
    let mut observations = std::collections::BTreeSet::new();
    for (id, entry) in report["patterns"].as_object().unwrap() {
        let profile = rustok_doctor::security_profile(id).unwrap();
        for field in ["family", "evidence_level", "observation", "review"] {
            assert_eq!(
                entry[field],
                serde_json::to_value(profile).unwrap()[field],
                "{id}"
            );
        }
        assert!(
            !profile.observation.is_empty() && !profile.review.is_empty(),
            "{id}"
        );
        assert!(observations.insert(profile.observation), "{id}");
        levels.insert(profile.evidence_level.label());
    }
    assert_eq!(
        levels,
        std::collections::BTreeSet::from(["potential_vulnerability", "review_candidate"])
    );
    assert_eq!(
        report["patterns"].as_object().unwrap().len() as u64,
        report["source_rules"].as_u64().unwrap() + report["compiler_rules"].as_u64().unwrap()
    );
}

#[test]
fn security_coverage_reconciles_every_rule_with_family_and_full_catalog() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let full = doctor(&root, &["coverage", "--json"]);
    let security = doctor(&root, &["coverage", "--security", "--json"]);
    assert!(full.status.success() && security.status.success());
    let full: Value = serde_json::from_slice(&full.stdout).unwrap();
    let security: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert!(full.get("families").is_none());
    let patterns = security["patterns"].as_object().unwrap();
    let all = full["patterns"].as_object().unwrap();

    let mut expected = std::collections::BTreeMap::<&str, [u64; 5]>::new();
    let mut excluded = [0u64; 3];
    for (id, coverage) in all {
        let Some(entry) = patterns.get(id) else {
            let index = match coverage.as_str().unwrap() {
                "source" => 0,
                "compiler" => 1,
                "owner_review" => 2,
                other => panic!("unknown coverage {other}"),
            };
            excluded[index] += 1;
            continue;
        };
        assert_eq!(entry["coverage"], *coverage, "{id}");
        let counts = expected
            .entry(entry["family"].as_str().unwrap())
            .or_default();
        match coverage.as_str().unwrap() {
            "source" => counts[0] += 1,
            "compiler" => counts[1] += 1,
            other => panic!("unexpected selected coverage {other}"),
        }
        counts[2] += u64::from(entry["contract_review"].as_bool().unwrap());
        match entry["evidence_level"].as_str().unwrap() {
            "potential_vulnerability" => counts[3] += 1,
            "review_candidate" => counts[4] += 1,
            other => panic!("unknown evidence level {other}"),
        }
    }
    let fields = [
        "source_rules",
        "compiler_rules",
        "contract_review_rules",
        "potential_vulnerability_rules",
        "review_candidate_rules",
    ];
    let families = security["families"].as_object().unwrap();
    assert_eq!(families.len(), expected.len());
    for (family, counts) in &expected {
        for (field, count) in fields.iter().zip(counts) {
            assert_eq!(families[*family][*field], *count, "{family}: {field}");
        }
    }
    for (field, count) in [
        "unclassified_source_rules",
        "unclassified_compiler_rules",
        "unclassified_owner_review_patterns",
    ]
    .iter()
    .zip(excluded)
    {
        assert_eq!(security[*field], count, "{field}");
    }
    for index in 0..3 {
        assert_eq!(
            security[fields[index]],
            expected.values().map(|counts| counts[index]).sum::<u64>()
        );
    }
    assert_eq!(
        patterns.len() as u64 + excluded.iter().sum::<u64>(),
        all.len() as u64
    );

    let human = doctor(&root, &["coverage", "--security"]);
    assert!(human.status.success());
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains(&format!(
        "Outside this security projection: {} source rules, {} compiler rules, {} owner-review catalog patterns",
        excluded[0], excluded[1], excluded[2]
    )));
    for (family, counts) in expected {
        assert!(human.contains(&format!(
            "{family}: {} source, {} compiler, {} contract review; {} potential vulnerability, {} review candidate (rule counts)",
            counts[0], counts[1], counts[2], counts[3], counts[4]
        )));
    }
}

#[test]
fn secret_debug_owner_review_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/common/settings.rs";
    fs::create_dir_all(root.join("apps/server/src/common")).unwrap();
    fs::write(
        root.join(path),
        r#"struct SmtpSettings { password: String }
impl std::fmt::Debug for SmtpSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpSettings")
            .field("SYNTHETIC_DEBUG_SECRET_SENTINEL", &self.password)
            .finish()
    }
}
"#,
    )
    .unwrap();
    let hygiene = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(hygiene.status.success(), "{hygiene:?}");
    let report: Value = serde_json::from_slice(&hygiene.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_DEBUG_SECRET_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_DEBUG_SECRET_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-DEBUG-CONFIG-SECRET-REDACTION"
    );
    let profile = &report["security_rules"]["P-DEBUG-CONFIG-SECRET-REDACTION"];
    assert_eq!(profile["family"], "information_exposure");
    assert_eq!(profile["evidence_level"], "potential_vulnerability");
}

#[test]
fn secret_debug_ack_owner_security_projection_redacts_enum_match() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-iggy-connector/src/lib.rs";
    fs::create_dir_all(root.join("crates/modules/rustok-iggy-connector/src")).unwrap();
    fs::write(
        root.join(path),
        r#"enum ConnectorAckToken { IggySdk { delivery_nonce: uuid::Uuid } }
impl std::fmt::Debug for ConnectorAckToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IggySdk { delivery_nonce: nonce } => f.debug_struct("ConnectorAckToken::IggySdk")
                .field("SYNTHETIC_ACK_DEBUG_SENTINEL", nonce)
                .finish(),
        }
    }
}
"#,
    )
    .unwrap();
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_ACK_DEBUG_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_ACK_DEBUG_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-DEBUG-CONFIG-SECRET-REDACTION"
    );
    assert_eq!(report["findings"][0]["line"], 6);
}

#[test]
fn secret_debug_security_policy_projection_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-security/src/entities/policy.rs";
    fs::create_dir_all(root.join("crates/modules/rustok-security/src/entities")).unwrap();
    fs::write(
        root.join(path),
        r#"struct Model { captcha_secret_key: Option<String> }
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("SYNTHETIC_CAPTCHA_DEBUG_SENTINEL", &self.captcha_secret_key)
            .finish()
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(
        String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_CAPTCHA_DEBUG_SENTINEL")
    );
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_CAPTCHA_DEBUG_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-DEBUG-CONFIG-SECRET-REDACTION";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
    assert_eq!(
        data["security_rules"][id]["evidence_level"],
        "potential_vulnerability"
    );
}

#[test]
fn auth_crypto_owner_review_is_advisory_and_classified() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-auth/src/credentials.rs";
    fs::create_dir_all(root.join("crates/modules/rustok-auth/src")).unwrap();
    fs::write(
        root.join(path),
        r#"use rand_core::{OsRng, RngCore};
pub fn password_hash_needs_rehash(password_hash: &str) -> bool {
    let Some((parsed, params)) = parse_bounded_password_hash(password_hash) else { return true; };
    if parsed.algorithm.as_str() != "argon2id" { return true; }
    if parsed.version != Some(0x13) { return true; }
    params.m_cost() < Params::DEFAULT_M_COST
        || params.t_cost() < Params::DEFAULT_T_COST
        || params.p_cost() < Params::DEFAULT_P_COST
}
pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}
"#,
    )
    .unwrap();
    let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(normal.status.success(), "{normal:?}");
    let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
    assert!(!report["findings"].as_array().unwrap().iter().any(|f| {
        f["pattern_id"] == "P-AUTH-PHC-REHASH-DIMENSIONS"
            || f["pattern_id"] == "P-AUTH-REFRESH-RNG-FAILURE"
    }));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    let profiles = report["security_rules"].as_object().unwrap();
    for id in ["P-AUTH-PHC-REHASH-DIMENSIONS", "P-AUTH-REFRESH-RNG-FAILURE"] {
        assert_eq!(profiles[id]["family"], "cryptography");
        assert_eq!(profiles[id]["evidence_level"], "potential_vulnerability");
        let matches = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["pattern_id"] == id)
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["confidence"], "heuristic");
        assert_eq!(
            matches[0]["content"],
            "[source evidence omitted in security review]"
        );
    }
}

#[test]
fn remote_credential_file_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/utils/rustok-secrets/src/remote.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"impl SecretResolver for KubernetesSecretResolver {
    async fn resolve(&self, key: &str) -> Result<SecretString> {
        let token = tokio::fs::read_to_string(&self.token_path).await.map_err(kubernetes_error)?; let marker = "SYNTHETIC_FILE_SENTINEL";
        fetch(key, token).await
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_FILE_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_FILE_SENTINEL"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-FULL-STREAM-BUFFER";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
    assert_eq!(
        data["security_rules"][id]["evidence_level"],
        "potential_vulnerability"
    );
}

#[test]
fn mounted_secret_read_boundary_owner_review_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/utils/rustok-secrets/src/lib.rs";
    fs::create_dir_all(root.join("crates/utils/rustok-secrets/src")).unwrap();
    fs::write(
        root.join(path),
        r#"impl SecretResolver for MountedFileResolver {
    async fn resolve(&self, key: &str) -> Result<SecretString, SecretError> {
        let path = self.root.join(key);
        let root = self.root.canonicalize().map_err(error)?;
        let path = path.canonicalize().map_err(error)?;
        if !path.starts_with(&root) { return Err(error); }
        let value = tokio::fs::read_to_string(path).await.map_err(|_| "SYNTHETIC_MOUNTED_SECRET")?;
        Ok(SecretString::from(value))
    }
}
"#,
    )
    .unwrap();
    let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(normal.status.success(), "{normal:?}");
    let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
    assert!(
        !report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["pattern_id"] == "P-MOUNTED-SECRET-READ-BOUNDARY")
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_MOUNTED_SECRET"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_MOUNTED_SECRET"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-MOUNTED-SECRET-READ-BOUNDARY"
    );
    assert_eq!(
        report["security_rules"]["P-MOUNTED-SECRET-READ-BOUNDARY"]["family"],
        "network_filesystem"
    );
}

#[test]
fn artifact_http_direct_client_owner_review_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-modules/src/capability_http.rs";
    fs::create_dir_all(root.join("crates/modules/rustok-modules/src")).unwrap();
    fs::write(
        root.join(path),
        r#"use reqwest::Client;
fn restricted_http_client_builder(timeout: Duration) -> reqwest::ClientBuilder {
    Client::builder().timeout(SYNTHETIC_PROXY_SENTINEL).redirect(reqwest::redirect::Policy::none())
}
"#,
    )
    .unwrap();
    let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(normal.status.success(), "{normal:?}");
    let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_PROXY_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PROXY_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-ARTIFACT-HTTP-DIRECT-CLIENT";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(report["security_rules"][id]["family"], "network_filesystem");
    assert_eq!(
        report["security_rules"][id]["evidence_level"],
        "potential_vulnerability"
    );
}

#[test]
fn url_owner_security_reviews_are_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let pairs = [
        (
            "apps/server/src/controllers/oauth.rs",
            "P-OAUTH-REGISTERED-CALLBACK-POLICY",
            r#"async fn validate_authorize_request() -> Result<()> {
    if !app.redirect_uris_list().contains(&redirect_uri) { return Err(SYNTHETIC_URL_SENTINEL); }
    Ok(())
}"#,
        ),
        (
            "crates/utils/rustok-secrets/src/remote.rs",
            "P-REMOTE-SECRET-URL-CONSTRUCTION",
            r#"impl SecretResolver for KubernetesSecretResolver {
    async fn resolve(&self, key: &str) {
        let SYNTHETIC_URL_SENTINEL = self.client.get(format!("{}/api/v1/namespaces/{}/secrets/{}", self.api_server, self.namespace, name));
    }
}"#,
        ),
    ];
    for (path, id, source) in pairs {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), source).unwrap();
        let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
        assert!(normal.status.success(), "{normal:?}");
        let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
        assert_eq!(report["total_findings"], 0);
        let inclusive = doctor(
            root,
            &[
                "hygiene",
                "--path",
                path,
                "--include-contract-review",
                "--json",
            ],
        );
        assert!(inclusive.status.success(), "{inclusive:?}");
        assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_URL_SENTINEL"));
        let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
        assert!(security.status.success(), "{security:?}");
        assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_URL_SENTINEL"));
        let report: Value = serde_json::from_slice(&security.stdout).unwrap();
        assert_eq!(report["total_findings"], 1);
        assert_eq!(report["findings"][0]["pattern_id"], id);
        assert_eq!(report["security_rules"][id]["family"], "network_filesystem");
        assert_eq!(
            report["security_rules"][id]["evidence_level"],
            "potential_vulnerability"
        );
    }
}

#[test]
fn http_owner_whole_body_security_projection_uses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-payment/src/stripe_provider.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"impl StripePaymentProvider {
    async fn post_form<T>(&self) -> PaymentResult<T> {
        let request = self.client.post(url).form(form);
        let response = request.send().await.map_err(error)?;
        response.json::<T>().await.map_err(SYNTHETIC_RESPONSE_SENTINEL)
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_RESPONSE_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_RESPONSE_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-RUST-HTTP-FULL-BODY-BUFFER";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(report["security_rules"][id]["family"], "resource_safety");
}

#[test]
fn captcha_http_owner_security_projection_uses_existing_body_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-security/src/adapters/captcha.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"#[cfg(feature = "captcha-http")]
pub mod http_adapters {
    struct RecaptchaVerifier { client: reqwest::Client }
    impl CaptchaVerifierPort for RecaptchaVerifier {
        async fn verify(&self, token: &str) -> Result<bool> {
            let response = self.client.post("https://provider.invalid/verify").form(&token).send().await?;
            let body: VerificationApiResponse = response.json().await.map_err(SYNTHETIC_CAPTCHA_BODY_SENTINEL)?;
            Ok(body.success)
        }
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_CAPTCHA_BODY_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_CAPTCHA_BODY_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-FULL-BODY-BUFFER";
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(report["security_rules"][id]["family"], "resource_safety");
    assert_eq!(
        report["security_rules"][id]["evidence_level"],
        "potential_vulnerability"
    );
}

#[test]
fn whole_object_upload_security_projection_retains_existing_rule_and_redaction() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-modules/src/data/upload.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use super::*;
struct SeaOrmArtifactDataObjectUploadService<A> { storage: StorageRuntime, authorizer: A }
impl<A> SeaOrmArtifactDataObjectUploadService<A> {
    async fn complete(&self, rows: Vec<Row>) -> Result<()> {
        for row in rows {
            let bytes = self.storage.objects.get(&row.key).await?.bytes().await.map_err(SYNTHETIC_CHUNK_BODY_MARKER)?;
            verify(&bytes)?;
        }
        Ok(())
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_CHUNK_BODY_MARKER"));
    let security = doctor(root, &["security", "--path", path, "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_CHUNK_BODY_MARKER"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-FULL-STREAM-BUFFER";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
    assert_eq!(
        data["security_rules"][id]["evidence_level"],
        "potential_vulnerability"
    );
}

#[test]
fn permit_owner_security_projection_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let pairs = [
        (
            "apps/server/src/auth.rs",
            "P-AUTH-CREDENTIAL-WORK-ADMISSION",
            r#"pub async fn hash_password_async(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || hash_password(&SYNTHETIC_PERMIT_SENTINEL)).await.map_err(error)?
}"#,
        ),
        (
            "crates/modules/rustok-modules/src/oci_transport.rs",
            "P-OCI-REQUEST-PERMIT-REENTRY",
            r#"struct OciResponse { response: reqwest::Response, _permit: tokio::sync::OwnedSemaphorePermit }
impl OciRegistryTransport {
    async fn push_blob(&self) -> Result<()> {
        let response = self.request(OciRequest { method: Method::HEAD }).await?;
        match response.response.status() {
            StatusCode::OK => return Ok(()),
            StatusCode::NOT_FOUND => {}, // SYNTHETIC_PERMIT_SENTINEL
            _ => return Err(error()),
        }
        let response = self.request(OciRequest { method: Method::POST }).await?;
        Ok(())
    }
}"#,
        ),
    ];
    for (path, id, source) in pairs {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), source).unwrap();
        let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
        assert!(normal.status.success(), "{normal:?}");
        let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
        assert_eq!(report["total_findings"], 0);
        let inclusive = doctor(
            root,
            &[
                "hygiene",
                "--path",
                path,
                "--include-contract-review",
                "--json",
            ],
        );
        assert!(inclusive.status.success(), "{inclusive:?}");
        if id == "P-AUTH-CREDENTIAL-WORK-ADMISSION" {
            assert!(
                String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_PERMIT_SENTINEL")
            );
        }
        let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
        assert!(security.status.success(), "{security:?}");
        assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PERMIT_SENTINEL"));
        let report: Value = serde_json::from_slice(&security.stdout).unwrap();
        assert_eq!(report["total_findings"], 1);
        assert_eq!(report["findings"][0]["pattern_id"], id);
        assert_eq!(
            report["findings"][0]["content"],
            "[source evidence omitted in security review]"
        );
        assert_eq!(report["security_rules"][id]["family"], "resource_safety");
        assert_eq!(
            report["security_rules"][id]["evidence_level"],
            "potential_vulnerability"
        );
    }
}

#[test]
fn deadline_and_media_security_reviews_are_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let pairs = [
        (
            "crates/modules/rustok-auth/src/credentials.rs",
            "P-AUTH-CREDENTIAL-QUEUE-DEADLINE",
            r#"impl CredentialWorkBudget {
    async fn reserve(&self) -> Result<OwnedSemaphorePermit> {
        if let Ok(permit) = self.try_reserve() { return Ok(permit); }
        let _waiting = self.waiting.try_acquire().map_err(error)?;
        tokio::time::timeout(self.wait_timeout, Arc::clone(&self.running).acquire_owned()).await.map_err(SYNTHETIC_DEADLINE_SENTINEL)?.map_err(error)
    }
}"#,
        ),
        (
            "crates/modules/rustok-media/src/controllers/mod.rs",
            "P-MEDIA-IMAGE-RESPONSE-ADMISSION",
            r#"pub async fn public_image() -> HttpResult<Response<Body>> {
    Response::builder().status(StatusCode::OK).body(Body::from(image.bytes)).map_err(SYNTHETIC_DEADLINE_SENTINEL)
}"#,
        ),
    ];
    for (path, id, source) in pairs {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), source).unwrap();
        let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
        assert!(normal.status.success(), "{normal:?}");
        let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
        assert_eq!(report["total_findings"], 0);
        let inclusive = doctor(
            root,
            &[
                "hygiene",
                "--path",
                path,
                "--include-contract-review",
                "--json",
            ],
        );
        assert!(inclusive.status.success(), "{inclusive:?}");
        assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_DEADLINE_SENTINEL"));
        let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
        assert!(security.status.success(), "{security:?}");
        assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_DEADLINE_SENTINEL"));
        let report: Value = serde_json::from_slice(&security.stdout).unwrap();
        assert_eq!(report["total_findings"], 1);
        assert_eq!(report["findings"][0]["pattern_id"], id);
        assert_eq!(report["security_rules"][id]["family"], "resource_safety");
        assert_eq!(
            report["security_rules"][id]["evidence_level"],
            "potential_vulnerability"
        );
    }
}

#[test]
fn exchange_deadline_security_reviews_are_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let pairs = [
        (
            "crates/utils/rustok-build-publication/src/credentials.rs",
            "P-CREDENTIAL-BROKER-EXCHANGE-DEADLINE",
            r#"impl RegistryCredentialBroker for CommandRegistryCredentialBroker {
    async fn acquire(&self) -> Result<()> {
        let output = tokio::spawn(read_bounded(stdout));
        let status = timeout(minimum_ttl, child.wait()).await.map_err(SYNTHETIC_EXCHANGE_SENTINEL)?;
        let output = output.await.map_err(error)?;
        Ok(())
    }
}"#,
        ),
        (
            "crates/modules/rustok-media/src/controllers/mod.rs",
            "P-MEDIA-MULTIPART-READ-DEADLINE",
            r#"async fn read_single_file(mut multipart: Multipart) -> Result<()> {
    let field = multipart.next_field().await.map_err(SYNTHETIC_EXCHANGE_SENTINEL)?;
    Ok(())
}"#,
        ),
    ];
    for (path, id, source) in pairs {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), source).unwrap();
        let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
        assert!(normal.status.success(), "{normal:?}");
        let normal_report: Value = serde_json::from_slice(&normal.stdout).unwrap();
        assert!(
            !normal_report["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["pattern_id"] == id)
        );
        let inclusive = doctor(
            root,
            &[
                "hygiene",
                "--path",
                path,
                "--include-contract-review",
                "--json",
            ],
        );
        assert!(inclusive.status.success(), "{inclusive:?}");
        assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_EXCHANGE_SENTINEL"));
        let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
        assert!(security.status.success(), "{security:?}");
        assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_EXCHANGE_SENTINEL"));
        let report: Value = serde_json::from_slice(&security.stdout).unwrap();
        let hits = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["pattern_id"] == id)
            .collect::<Vec<_>>();
        assert_eq!(hits.len(), 1);
        assert_eq!(report["security_rules"][id]["family"], "resource_safety");
        assert_eq!(
            report["security_rules"][id]["evidence_level"],
            "potential_vulnerability"
        );
    }
}

#[test]
fn storage_probe_security_reviews_are_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/services/storage_health_probe.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"async fn run_owned_storage_probe() -> Result<()> {
    let guard = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT,
        await_worker_startup_or_stop(stop, Arc::clone(&state.operation_lock).lock_owned()))
        .await.map_err(error)?.ok_or_else(error)?;
    tokio::spawn(async move { operation.await }).await.map_err(SYNTHETIC_STORAGE_SENTINEL)?
}
async fn probe_storage_io() -> Result<()> {
    let cleanup = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT, storage.objects.delete(probe)).await;
    if !matches!(cleanup, Ok(Ok(()))) { return Err(error()); }
    round_trip.map_err(str::to_owned)
}
"#).unwrap();
    let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(normal.status.success(), "{normal:?}");
    let normal_report: Value = serde_json::from_slice(&normal.stdout).unwrap();
    let ids = [
        "P-STORAGE-PROBE-WAITER-CANCELLATION",
        "P-STORAGE-PROBE-CLEANUP-VERIFICATION",
    ];
    assert!(
        !normal_report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| ids.iter().any(|id| f["pattern_id"] == *id))
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_STORAGE_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_STORAGE_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    for id in ids {
        let hits = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["pattern_id"] == id)
            .collect::<Vec<_>>();
        assert_eq!(hits.len(), 1);
        assert_eq!(report["security_rules"][id]["family"], "resource_safety");
        assert_eq!(
            report["security_rules"][id]["evidence_level"],
            "potential_vulnerability"
        );
    }
}

#[test]
fn storage_probe_owned_spawn_keeps_security_review_and_ordinary_cost_separate() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/services/storage_health_probe.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    let source = r#"async fn run_owned_storage_probe(
    state: &StorageHealthProbeState, stop: &StopHandle,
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
async fn unrelated() { tokio::spawn(async { work().await }).await; }
"#;
    fs::write(root.join(path), source).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    let data: Value = serde_json::from_slice(&ordinary.stdout).unwrap();
    let spawn_lines: Vec<_> = data["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["pattern_id"] == "P-RUST-UNNECESSARY-TASK-SPAWN")
        .map(|f| f["line"].as_u64().unwrap())
        .collect();
    assert_eq!(spawn_lines, [16]);
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&security.stdout).unwrap()["total_findings"],
        0
    );
    fs::write(
        root.join(path),
        source.replace("let _guard = guard;", "let _ = guard;"),
    )
    .unwrap();
    let regression = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(regression.status.success(), "{regression:?}");
    let report: Value = serde_json::from_slice(&regression.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    assert_eq!(
        report["findings"][0]["pattern_id"],
        "P-STORAGE-PROBE-WAITER-CANCELLATION"
    );
}

#[test]
fn rate_limiter_absence_security_review_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/policy.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"use async_graphql::extensions::{Extension, NextExecute};
impl Extension for Policy {
    async fn execute(&self, ctx: &ExtensionContext<'_>, operation_name: Option<&str>, next: NextExecute<'_>) -> Response {
        let Some(SYNTHETIC_LIMITER_SENTINEL) = self.limiter.as_ref() else {
            return next.run(ctx, operation_name).await;
        };
        match SYNTHETIC_LIMITER_SENTINEL.0.check_rate_limit(key).await { Ok(()) => {}, Err(_) => return denied() }
        next.run(ctx, operation_name).await
    }
}
"#).unwrap();
    let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(normal.status.success(), "{normal:?}");
    let report: Value = serde_json::from_slice(&normal.stdout).unwrap();
    assert_eq!(report["total_findings"], 0);
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_LIMITER_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_LIMITER_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-RATE-LIMITER-ABSENCE-BYPASS";
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(report["security_rules"][id]["family"], "error_security");
}

#[test]
fn credential_error_as_denial_security_review_is_advisory_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/auth.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join(path),
        r#"use rustok_auth::verify_password_async;
async fn authenticate() -> Result<bool, Error> {
    verify_password_async(candidate, hash).await.map_err(|_| Error::Unauthorized("SYNTHETIC_CREDENTIAL_SENTINEL"))
}
"#,
    ).unwrap();
    let normal = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(normal.status.success(), "{normal:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&normal.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_CREDENTIAL_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_CREDENTIAL_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-CREDENTIAL-ERROR-AS-DENIAL";
    assert_eq!(report["total_findings"], 1);
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(report["security_rules"][id]["family"], "error_security");
    assert_eq!(
        report["security_rules"][id]["evidence_level"],
        "review_candidate"
    );
}

#[test]
fn match_error_fallback_security_review_is_nonblocking_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/lookup.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join(path),
        r#"async fn lookup() -> Result<Option<Record>, Error> {
    match repository.get(id).await {
        Ok(record) => Ok(Some(record)),
        Err(_SYNTHETIC_LOOKUP_ERROR_SENTINEL) => Ok(None),
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_LOOKUP_ERROR_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_LOOKUP_ERROR_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-MATCH-ERROR-FALLBACK";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "error_security");
    assert_eq!(
        data["security_rules"][id]["evidence_level"],
        "review_candidate"
    );
}

#[test]
fn lookup_ok_absence_security_review_is_nonblocking_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/lookup.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join(path),
        r#"async fn lookup() -> Result<Option<Record>, Error> {
    let candidate = repository.get(id).await.ok();
    let Some(SYNTHETIC_LOOKUP_OPTION_SENTINEL) = candidate else { return Ok(None); };
    Ok(Some(SYNTHETIC_LOOKUP_OPTION_SENTINEL))
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(
        String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_LOOKUP_OPTION_SENTINEL")
    );
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_LOOKUP_OPTION_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-MATCH-ERROR-FALLBACK";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "error_security");
}

#[test]
fn operation_error_as_not_found_security_review_is_nonblocking_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/lookup.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join(path),
        r#"async fn lookup() -> Result<Record, Error> {
    repository.get(id).await.map_err(|_| Error::NotFound("SYNTHETIC_LOOKUP_FAILURE_SENTINEL"))
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(
        String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_LOOKUP_FAILURE_SENTINEL")
    );
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_LOOKUP_FAILURE_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-OPERATION-ERROR-AS-NOT-FOUND";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "error_security");
    assert_eq!(
        data["security_rules"][id]["evidence_level"],
        "review_candidate"
    );
}

#[test]
fn graphql_internal_error_security_review_is_nonblocking_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/graphql.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"use async_graphql::FieldError;
use rustok_api::graphql::GraphQLError;
fn map_error(error: OwnerError) -> FieldError {
    match error {
        OwnerError::Database(SYNTHETIC_INTERNAL_SENTINEL) => <FieldError as GraphQLError>::internal_error(&SYNTHETIC_INTERNAL_SENTINEL.to_string()),
        OwnerError::Validation(message) => FieldError::new(message),
    }
}
"#).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_INTERNAL_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_INTERNAL_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn http_internal_error_security_review_is_nonblocking_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/http.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"use rustok_web::HttpError;
async fn lookup() -> Result<Record, HttpError> {
    repository.get(id).await.map_err(|SYNTHETIC_HTTP_SENTINEL| HttpError::internal(format!("failed: {SYNTHETIC_HTTP_SENTINEL}")))
}
"#).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_HTTP_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_HTTP_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn local_http_internal_error_security_review_preserves_redaction_and_gate() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/http.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"use axum::{http::StatusCode, response::{IntoResponse, Response}};
struct LocalError { status: StatusCode, message: String }
impl LocalError {
    fn internal_error(message: String) -> Self {
        Self { status: StatusCode::INTERNAL_SERVER_ERROR, message }
    }
}
impl IntoResponse for LocalError {
    fn into_response(self) -> Response { (self.status, self.message).into_response() }
}
fn map_error(error: OwnerError) -> LocalError {
    match error {
        OwnerError::Database(SYNTHETIC_LOCAL_HTTP_SENTINEL) => LocalError::internal_error(SYNTHETIC_LOCAL_HTTP_SENTINEL.to_string()),
        _ => LocalError::internal_error("fixed".to_string()),
    }
}
"#).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_LOCAL_HTTP_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_LOCAL_HTTP_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn server_fn_internal_error_security_review_preserves_gate_and_redaction() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/transport.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
fn map_error(err: rustok_demo::OwnerError) -> ServerFnError {
    match err {
        rustok_demo::OwnerError::Configuration(SYNTHETIC_SERVER_FN_SENTINEL) => ServerFnError::new(format!("Configuration: {SYNTHETIC_SERVER_FN_SENTINEL}")),
        rustok_demo::OwnerError::Database(_) => ServerFnError::new("Internal database error"),
        _ => ServerFnError::new("Unavailable"),
    }
}
#[server(prefix = "/api/fn", endpoint = "demo")]
async fn demo() -> Result<Record, ServerFnError> {
    #[cfg(feature = "ssr")]
    { service().read().await.map_err(map_error) }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("SSR required")) }
}
"#).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_SERVER_FN_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_SERVER_FN_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn classified_database_graphql_security_review_preserves_gate_and_redaction() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/graphql.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"use async_graphql::ErrorExtensions;
fn map_error(SYNTHETIC_DB_SENTINEL: OwnerError) -> async_graphql::Error {
    let code = match &SYNTHETIC_DB_SENTINEL {
        OwnerError::Database(_) => "INTERNAL_SERVER_ERROR",
        OwnerError::Validation(_) => "BAD_REQUEST",
    };
    async_graphql::Error::new(SYNTHETIC_DB_SENTINEL.to_string()).extend_with(|_, ext| ext.set("code", code))
}
"#).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_DB_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_DB_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn managed_child_environment_security_review_preserves_gate_and_redaction() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/process.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join(path),
        r#"use tokio::process::Command;
fn launch(settings: &DeploymentSettings) -> Result<Child, Error> {
    let mut SYNTHETIC_ENV_SENTINEL = Command::new(&settings.executable);
    SYNTHETIC_ENV_SENTINEL.envs(&settings.environment).env("SERVICE_PASSWORD", &settings.password);
    SYNTHETIC_ENV_SENTINEL.spawn().map_err(map_error)
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_ENV_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_ENV_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-MANAGED-CHILD-AMBIENT-ENVIRONMENT";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
    assert_eq!(
        data["security_rules"][id]["evidence_level"],
        "review_candidate"
    );
}

#[test]
fn credential_form_redirect_security_review_is_nonblocking_and_redacted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/provider.rs";
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(path), r#"struct Provider { client: reqwest::Client, secret_key: String }
impl Provider {
    fn new(SYNTHETIC_FORM_SENTINEL: String) -> Self {
        Self { client: reqwest::Client::new(), secret_key: SYNTHETIC_FORM_SENTINEL }
    }
    async fn verify(&self, token: &str) -> Result<(), Error> {
        let params = vec![("secret", self.secret_key.as_str()), ("response", token)];
        let response = self.client.post("https://provider.invalid/verify").form(&params).send().await?;
        consume(response).await
    }
}
"#).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--strict", "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&ordinary.stdout).unwrap()["total_findings"],
        0
    );
    let inclusive = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(inclusive.status.success(), "{inclusive:?}");
    assert!(String::from_utf8_lossy(&inclusive.stdout).contains("SYNTHETIC_FORM_SENTINEL"));
    let report = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(report.status.success(), "{report:?}");
    assert!(!String::from_utf8_lossy(&report.stdout).contains("SYNTHETIC_FORM_SENTINEL"));
    let data: Value = serde_json::from_slice(&report.stdout).unwrap();
    let id = "P-RUST-CREDENTIAL-FORM-REDIRECT";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn setup_credential_file_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/utils/rustok-installer/src/secrets.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"fn read_secret_file(path: &str, label: &str) -> Result<String, SecretResolutionError> {
    let value = std::fs::read_to_string(path).map_err(|e| wrap(label, e, "SYNTHETIC_SETUP_SENTINEL"))?;
    Ok(value)
}
"#,
    ).unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_SETUP_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_SETUP_SENTINEL"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-FULL-STREAM-BUFFER";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
}

#[test]
fn ai_graphql_owner_error_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-ai/src/graphql/query.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use async_graphql::{Error, Object, Result};
#[Object]
impl AiQuery {
    async fn ai_query(&self) -> Result<()> {
        let value = crate::AiManagementService::list_provider_profiles(db, tenant).await.map_err(|e| Error::new(e.to_string()))?; let marker = "SYNTHETIC_AI_ERROR_SENTINEL";
        Ok(())
    }
}
"#,
    ).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_AI_ERROR_SENTINEL"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_AI_ERROR_SENTINEL"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn messenger_graphql_owner_error_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-messenger/src/graphql/query.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use async_graphql::{FieldError, Object, Result};
use crate::services::MessengerService;
#[Object]
impl MessengerQuery {
    async fn list(&self) -> Result<()> {
        let service = MessengerService::new(db, 1);
        let rows = service.list_conversations(tenant, user, 100, 0).await.map_err(|e| FieldError::new(e.to_string()))?; let marker = "SYNTHETIC_MESSENGER_ERROR";
        Ok(())
    }
}
"#,
    ).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_MESSENGER_ERROR"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_MESSENGER_ERROR"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn pages_graphql_fallback_error_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-pages/src/graphql/starters.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use async_graphql::ErrorExtensions;
use crate::PagesError;
fn starter_error(error: PagesError) -> async_graphql::Error {
    let code = match &error {
        PagesError::Validation(_) => "PAGE_STARTER_INVALID",
        _ => "PAGES_OPERATION_FAILED",
    };
    async_graphql::Error::new(error.to_string()).extend_with(|_, SYNTHETIC_PAGES_ERROR| SYNTHETIC_PAGES_ERROR.set("code", code))
}
"#,
    ).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_PAGES_ERROR"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PAGES_ERROR"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn alloy_graphql_storage_error_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/alloy/src/graphql/query.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use async_graphql::{Context, Object, Result};
use super::runtime_from_graphql_ctx;
#[Object]
impl AlloyQuery {
    async fn query(&self, ctx: &Context<'_>) -> Result<()> {
        let state = runtime_from_graphql_ctx(ctx)?;
        let value = state.storage.get(id).await.map_err(|e| async_graphql::Error::new(e.to_string()))?; let marker = "SYNTHETIC_ALLOY_ERROR";
        Ok(())
    }
}
"#,
    ).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_ALLOY_ERROR"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_ALLOY_ERROR"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn secret_debug_installer_plaintext_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/utils/rustok-installer/src/secrets.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"enum SecretValue { Plaintext { value: String }, Reference { reference: SecretRef } }
impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plaintext { value } => f.debug_struct("Plaintext").field("SYNTHETIC_INSTALLER_PASSWORD", value).finish(),
            Self::Reference { reference } => f.debug_struct("Reference").field("reference", reference).finish(),
        }
    }
}
"#,
    ).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_INSTALLER_PASSWORD"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_INSTALLER_PASSWORD"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-DEBUG-CONFIG-SECRET-REDACTION";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn secret_debug_auth_client_security_projection_reuses_existing_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-auth/ui/src/transport/cookie_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"struct CookieSessionResponse { access_token: String }
impl std::fmt::Debug for CookieSessionResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieSessionResponse").field("SYNTHETIC_AUTH_CLIENT_TOKEN", &self.access_token).finish()
    }
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_AUTH_CLIENT_TOKEN"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_AUTH_CLIENT_TOKEN"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-DEBUG-CONFIG-SECRET-REDACTION";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn secret_debug_siem_security_projection_redacts_header_evidence() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"struct SiemWebhookConfig { extra_headers: std::collections::HashMap<String, String> }
impl std::fmt::Debug for SiemWebhookConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SiemWebhookConfig").field("SYNTHETIC_SIEM_KEY", &self.extra_headers).finish()
    }
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_SIEM_KEY"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_SIEM_KEY"));
    let report: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(report["total_findings"], 1);
    let id = "P-DEBUG-CONFIG-SECRET-REDACTION";
    assert_eq!(report["findings"][0]["pattern_id"], id);
    assert_eq!(
        report["security_rules"][id]["family"],
        "information_exposure"
    );
}

#[test]
fn host_yaml_security_projection_reuses_existing_resource_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/host.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"async fn load_config() -> Result<HostConfig> {
    let environment = resolve_environment()?;
    let config_dir = resolve_config_dir()?;
    let path = config_dir.join(format!("{environment}.yaml"));
    let raw = tokio::fs::read_to_string(&path).await.map_err(|e| wrap(e, "SYNTHETIC_HOST_YAML"))?;
    parse_host_config(&raw, &path)
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_HOST_YAML"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_HOST_YAML"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-FULL-STREAM-BUFFER";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
}

#[test]
fn module_manifest_security_projection_reuses_resource_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "apps/server/src/modules/manifest/mod.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"impl ManifestManager {
    fn load_from_path(path: impl AsRef<Path>) -> Result<ModulesManifest, ManifestError> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|e| wrap(e, "SYNTHETIC_MODULE_MANIFEST"))?;
        toml::from_str(&raw).map_err(|e| wrap(e))
    }
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_MODULE_MANIFEST"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_MODULE_MANIFEST"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-FULL-STREAM-BUFFER";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
}

#[test]
fn file_type_preflight_security_projection_preserves_resource_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "src/provider_health_binding.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use std::fs;
fn read_retained_packet(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    if !metadata.file_type().is_file() || metadata.len() > LIMIT { return Err(Error::Invalid); }
    let bytes = fs::read(path).map_err(|e| wrap(e, "SYNTHETIC_RETAINED_PACKET"))?;
    if bytes.len() as u64 > LIMIT { return Err(Error::Invalid); }
    Ok(bytes)
}
"#,
    )
    .unwrap();
    let ordinary = doctor(root, &["hygiene", "--path", path, "--json"]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_RETAINED_PACKET"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_RETAINED_PACKET"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-FULL-STREAM-BUFFER";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
}

#[test]
fn ai_assignment_join_security_projection_preserves_existing_error_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-ai/src/graphql/query.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use async_graphql::{Context, Error, Object, Result};
#[Object]
impl AiQuery {
    async fn ai_agent_model_assignments(&self, ctx: &Context<'_>, agent_principal_id: Option<Uuid>) -> Result<Vec<Assignment>> {
        let assignments = match agent_principal_id {
            Some(id) => crate::AiManagementService::list_agent_model_assignments(db, tenant, id).await,
            None => crate::AiManagementService::list_tenant_agent_model_assignments(db, tenant).await,
        };
        Ok(assignments.map_err(|SYNTHETIC_AI_ASSIGNMENT_ERROR| Error::new(SYNTHETIC_AI_ASSIGNMENT_ERROR.to_string()))?.into_iter().map(Into::into).collect())
    }
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_AI_ASSIGNMENT_ERROR"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_AI_ASSIGNMENT_ERROR"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn newsletter_owner_security_projection_preserves_redaction() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-newsletter/src/graphql/mutation.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use async_graphql::*;
use crate::NewsletterGraphqlRuntimeData;
use crate::services::SubscriberService;
#[Object]
impl NewsletterMutation {
    async fn newsletter_subscribe(&self, ctx: &Context<'_>) -> Result<GqlSubscriber> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let service = SubscriberService::new(runtime.db.clone());
        let response = service.subscribe(tenant, input).await.map_err(|SYNTHETIC_NEWSLETTER_DB| Error::new(SYNTHETIC_NEWSLETTER_DB.to_string()))?;
        Ok(response.into())
    }
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_NEWSLETTER_DB"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_NEWSLETTER_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn pages_authoring_service_security_projection_preserves_error_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-pages/src/graphql/templates.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use async_graphql::{Context, Object, Result};
use sea_orm::DatabaseConnection;
use crate::PageTemplateService;
#[Object]
impl PageTemplateQuery {
    async fn list(&self, ctx: &Context<'_>) -> Result<Vec<Template>> {
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .list(tenant, security, locale).await.map(|rows| rows.into_iter().map(Into::into).collect())
            .map_err(|SYNTHETIC_PAGES_AUTHORING| async_graphql::Error::new(SYNTHETIC_PAGES_AUTHORING.to_string()))
    }
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_PAGES_AUTHORING"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PAGES_AUTHORING"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn pages_public_read_security_projection_keeps_redacted_message() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-pages/src/graphql/query.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use async_graphql::{Context, Object, Result};
use sea_orm::DatabaseConnection;
use rustok_core::events::TransactionalEventBus;
use crate::PageService;
async fn list_public_visible_pages(db: &DatabaseConnection, event_bus: &TransactionalEventBus, tenant: Uuid) -> Result<List> {
    let service = PageService::new(db.clone(), event_bus.clone());
    let result = service.list_public_visible_with_locale_fallback(tenant, filter, fallback, channel).await
        .map_err(|SYNTHETIC_PUBLIC_PAGE_DB| async_graphql::Error::new(SYNTHETIC_PUBLIC_PAGE_DB.to_string()))?;
    Ok(result)
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_PUBLIC_PAGE_DB"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PUBLIC_PAGE_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn search_native_core_error_security_projection_reuses_http_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-search/admin/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
#[path = "native_server_adapter/mapping.rs"]
mod mapping;
#[cfg(feature = "ssr")]
use mapping::*;
#[cfg(feature = "ssr")]
fn map_core_error(SYNTHETIC_SEARCH_DB: rustok_core::Error) -> ServerFnError {
    ServerFnError::new(SYNTHETIC_SEARCH_DB.to_string())
}
#[server(prefix = "/api/fn", endpoint = "search/bootstrap")]
async fn search_admin_bootstrap_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let diagnostics = rustok_search::SearchDiagnosticsService::snapshot(db, tenant, extensions).await.map_err(map_core_error)?;
        Ok(payload(diagnostics))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let ordinary = doctor(
        root,
        &[
            "hygiene",
            "--path",
            path,
            "--include-contract-review",
            "--json",
        ],
    );
    assert!(ordinary.status.success(), "{ordinary:?}");
    assert!(String::from_utf8_lossy(&ordinary.stdout).contains("SYNTHETIC_SEARCH_DB"));
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_SEARCH_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    assert_eq!(data["total_findings"], 1);
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn search_storefront_http_security_projection_reuses_redacted_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-search/storefront/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
fn server_error(SYNTHETIC_SEARCH_DB: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(SYNTHETIC_SEARCH_DB.to_string())
}
#[server(prefix = "/api/fn", endpoint = "search/storefront-search")]
async fn storefront() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let result = rustok_search::execute_audience_eligible_search(db, engine, query, channel, context).await.map_err(server_error)?;
        Ok(payload(result))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_SEARCH_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn ai_native_management_security_projection_reuses_http_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-ai/admin/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[cfg(feature = "ssr")]
fn server_error(SYNTHETIC_AI_DB: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(SYNTHETIC_AI_DB.to_string())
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
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_AI_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn region_native_security_projection_reuses_http_error_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-region/admin/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "region/create")]
async fn create() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_region::RegionService;
        let service = RegionService::new(db);
        let created = service.create_region(tenant, SYNTHETIC_REGION_DB).await.map_err(ServerFnError::new)?;
        Ok(payload(created))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_REGION_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn brand_native_security_projection_reuses_http_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-brand/admin/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "brand/detail")]
async fn detail() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_brand::{BrandPort, BrandService};
        let service = BrandService::new(db);
        let brand = service.get_brand(tenant, id, locale).await.map_err(|SYNTHETIC_BRAND_DB| ServerFnError::new(SYNTHETIC_BRAND_DB.to_string()))?;
        Ok(payload(brand))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_BRAND_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn pages_public_route_security_projection_reuses_http_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-pages/storefront/src/transport/host_route_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "pages/route-decision")]
async fn storefront_page_route_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_pages::{PageRouteService, PageService, PageBuilderArtifactService};
        use rustok_tenant::TenantService;
        let route_service = PageRouteService::new(db);
        for candidate_locale in locale_candidates {
            let route = match route_service.resolve(tenant, candidate_locale, slug).await {
                Ok(route) => route,
                Err(SYNTHETIC_ROUTE_DB) => return Err(ServerFnError::new(SYNTHETIC_ROUTE_DB.to_string())),
            };
            return Ok(payload(route));
        }
        Ok(not_found())
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_ROUTE_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn profiles_public_match_security_projection_reuses_http_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "profiles/storefront/profile")]
async fn profiles_storefront_profile_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_profiles::ProfilePresentationService;
        let profile = match ProfilePresentationService::for_audience(db, audience)
            .with_social_graph_runtime(social)
            .with_taxonomy_runtime(taxonomy)
            .get_profile_by_handle(tenant, handle, locale, fallback).await {
                Ok(profile) => profile,
                Err(SYNTHETIC_PROFILE_DB) => return Err(ServerFnError::new(SYNTHETIC_PROFILE_DB.to_string())),
            };
        Ok(payload(profile))
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PROFILE_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn profiles_graphql_database_alias_security_projection_reuses_error_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-profiles/src/graphql/query.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use async_graphql::FieldError;
use rustok_api::graphql::GraphQLError;
use crate::ProfileError;
fn map_profile_error(error: ProfileError) -> async_graphql::Error {
    let SYNTHETIC_PROFILE_DB = error.to_string();
    match error {
        ProfileError::PresentationUnavailable | ProfileError::Database(_) => <FieldError as GraphQLError>::internal_error(&SYNTHETIC_PROFILE_DB),
        _ => <FieldError as GraphQLError>::bad_user_input("bad request"),
    }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_PROFILE_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn navigation_native_tail_security_projection_reuses_http_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/modules/rustok-navigation/storefront/src/transport/native_server_adapter.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"use leptos::prelude::*;
#[server(prefix = "/api/fn", endpoint = "navigation/active-menu")]
async fn active_menu_native() -> Result<Payload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_navigation::MenuBindingService;
        use rustok_tenant::TenantService;
        let tenant = if let Some(tenant) = context { tenant } else {
            TenantService::new(db).get_tenant_by_slug(slug).await.map_err(|_| ServerFnError::new("unavailable"))?
        };
        match MenuBindingService::new(db).get_active(tenant, security, channel, location, locale).await {
            Ok(menu) => Ok(payload(menu)),
            Err(SYNTHETIC_MENU_DB) => Err(ServerFnError::new(SYNTHETIC_MENU_DB)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    { Err(ServerFnError::new("requires ssr")) }
}
"#).unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_MENU_DB"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn siem_owner_diagnostics_security_projection_redacts_url_evidence() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use tracing::warn;
struct SiemWebhookConfig { url: String, batch_size: usize }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
enum SiemConfig { Disabled, Webhook(SiemWebhookConfig) }
struct SecurityAudit { siem: SiemConfig }
impl SiemWebhookExporter {
    async fn send_batch(&self, events: &[AuditEvent]) {
        let mut req = self.client.post(&self.config.url).json(&payload);
        match req.send().await {
            Err(SYNTHETIC_SIEM_URL) => {
                warn!(error = %SYNTHETIC_SIEM_URL, count = events.len(), "failed");
            }
            _ => {}
        }
    }
}
"#,
    )
    .unwrap();
    let security = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(security.status.success(), "{security:?}");
    assert!(!String::from_utf8_lossy(&security.stdout).contains("SYNTHETIC_SIEM_URL"));
    let data: Value = serde_json::from_slice(&security.stdout).unwrap();
    let id = "P-BOUNDED-OWNER-FACTS";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn security_siem_batch_allocation_uses_existing_resource_family() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"struct AuditEvent { id: u64 }
struct SiemWebhookConfig { url: String, batch_size: usize }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
enum SiemConfig { Disabled, Webhook(SiemWebhookConfig) }
struct SecurityAudit { siem: SiemConfig }
impl SecurityAudit {
    async fn run(mut self) {
        let batch_size = match &self.siem {
            SiemConfig::Webhook(cfg) => cfg.batch_size.max(1),
            SiemConfig::Disabled => 1,
        };
        let mut batch: Vec<AuditEvent> = Vec::with_capacity(batch_size);
    }
}
"#,
    )
    .unwrap();
    let output = doctor(root, &["security", "--path", path, "--json"]);
    assert!(output.status.success(), "{output:?}");
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = "P-UNBOUNDED-ALLOC-OOM";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
}

#[test]
fn security_siem_webhook_redirect_reuses_advisory_redacted_rule() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(root.join(path), r#"struct AuditEvent { id: u64 }
struct SiemWebhookConfig { url: String }
struct SiemWebhookExporter { config: SiemWebhookConfig, client: reqwest::Client }
impl SiemWebhookExporter {
    fn new(config: SiemWebhookConfig) -> Self {
        let client = reqwest::Client::builder().timeout(SYNTHETIC_SIEM_TIMEOUT).build().unwrap_or_default();
        Self { client, config }
    }
    async fn send_batch(&self, events: &[AuditEvent]) {
        let payload = match serde_json::to_value(events) {
            Ok(v) => v,
            Err(e) => { return; }
        };
        let req = self.client.post(&self.config.url).json(&payload);
        match req.send().await { Ok(resp) => {}, Err(e) => {} }
    }
}
"#).unwrap();
    let output = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SYNTHETIC_SIEM_TIMEOUT"));
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = "P-RUST-CREDENTIAL-FORM-REDIRECT";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "information_exposure");
}

#[test]
fn security_siem_audit_retained_sender_is_resource_advisory() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = "crates/libs/rustok-core/src/security/audit.rs";
    fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
    fs::write(
        root.join(path),
        r#"use tokio::sync::mpsc;
struct AuditEvent { id: u64 }
enum SiemConfig { Disabled, Webhook(SiemWebhookConfig) }
struct SiemWebhookConfig {}
struct SiemWebhookExporter {}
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
        while let Some(SYNTHETIC_AUDIT_EVENT) = self.receiver.recv().await {
            batch.push(SYNTHETIC_AUDIT_EVENT);
        }
        if let Some(ref exp) = exporter && !batch.is_empty() {
            exp.send_batch(&batch).await;
        }
    }
}
"#,
    )
    .unwrap();
    let output = doctor(root, &["security", "--path", path, "--strict", "--json"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SYNTHETIC_AUDIT_EVENT"));
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = "P-SIEM-AUDIT-RETAINED-SENDER";
    assert_eq!(data["total_findings"], 1);
    assert_eq!(data["findings"][0]["pattern_id"], id);
    assert_eq!(data["security_rules"][id]["family"], "resource_safety");
}
