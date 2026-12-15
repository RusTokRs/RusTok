//! D04.3 test-only comparison. Never publishes or suppresses findings.
use std::{collections::BTreeSet, path::Path};

use crate::catalog::rule::RAW_SQL_INTERP;

use super::{sql::flow_preview, validation_preview};

pub(super) type Key = (&'static str, usize);

/// Observe exactly one legacy scan for both fixture producers.
pub(super) struct Observed {
    pub(super) legacy: BTreeSet<Key>,
    pub(super) sql: BTreeSet<usize>,
    pub(super) lexical_guard: BTreeSet<usize>,
    pub(super) ast: BTreeSet<usize>,
    pub(super) parse_failed: bool,
}

impl Observed {
    pub(super) fn scan(path: &Path, original: &str) -> Self {
        let mut result = Self {
            legacy: BTreeSet::new(), sql: BTreeSet::new(),
            lexical_guard: BTreeSet::new(), ast: BTreeSet::new(),
            parse_failed: false,
        };
        let (findings, parse_error) = super::scan_crate_source_observed(
            path, original, &BTreeSet::new(), |line, sql, guard, ast| {
                if sql { result.sql.insert(line); }
                if guard { result.lexical_guard.insert(line); }
                if ast { result.ast.insert(line); }
            });
        result.legacy = findings.into_iter()
            .filter(|finding| finding.pattern_id == RAW_SQL_INTERP.id()
                || validation_preview::RULES.contains(&finding.pattern_id))
            .map(|finding| (finding.pattern_id, finding.line)).collect();
        result.parse_failed = parse_error.is_some();
        result
    }
}

/// Positive observations are retained even for an incomplete group. Missing
/// legacy keys in that group cannot be labeled confirmed coverage differences.
#[derive(Debug, Default, PartialEq, Eq)]
struct Report {
    shared: BTreeSet<Key>,
    legacy_only: BTreeSet<Key>,
    unassessed_legacy: BTreeSet<Key>,
    preview_only: BTreeSet<Key>,
    excluded: BTreeSet<Key>,
    multiple_evidence: Vec<(Key, usize)>,
    conditional_sql: Vec<usize>,
    split_sql_anchors: Vec<(usize, usize)>,
    sql_incomplete: bool,
    validation_incomplete: bool,
    parse_failed: bool,
}

impl Report {
    fn record_missing(&mut self, keys: impl IntoIterator<Item = Key>, incomplete: bool) {
        if incomplete {
            self.unassessed_legacy.extend(keys);
        } else {
            self.legacy_only.extend(keys);
        }
    }
}

fn compare(path: &Path, original: &str) -> Report {
    let observed = Observed::scan(path, original);
    let mut report = Report { parse_failed: observed.parse_failed, ..Report::default() };
    let sql_rule = RAW_SQL_INTERP.id();
    match flow_preview::compare_observed(original, &observed) {
        Ok(sql) => {
            report.sql_incomplete = sql.incomplete;
            report.shared.extend(sql.shared.into_iter().map(|line| (sql_rule, line)));
            report.record_missing(sql.legacy_only.into_iter().map(|line| (sql_rule, line)), sql.incomplete);
            report.preview_only.extend(sql.preview_only.into_iter().map(|line| (sql_rule, line)));
            report.excluded.extend(sql.excluded_preview_lines.into_iter().map(|line| (sql_rule, line)));
            report.multiple_evidence.extend(sql.multiple_preview_sinks.into_iter()
                .map(|(line, count)| ((sql_rule, line), count)));
            report.conditional_sql = sql.conditional_lines;
            report.split_sql_anchors = sql.split_call_lines;
        }
        Err(_) => {
            report.parse_failed = true;
            report.sql_incomplete = true;
            report.record_missing(observed.legacy.iter().copied()
                .filter(|(rule, _)| *rule == sql_rule), true);
        }
    }
    let validation = validation_preview::compare_observed(original, &observed);
    report.validation_incomplete = validation.incomplete;
    report.shared.extend(validation.shared);
    report.record_missing(validation.legacy_only, validation.incomplete);
    report.preview_only.extend(validation.preview_only);
    report.excluded.extend(validation.excluded);
    report.multiple_evidence.extend(validation.multiple_evidence);
    report.multiple_evidence.sort_unstable();
    // Comparison must partition all old keys exactly once, not just count
    // them. The fixture report has no authority to remove a public finding.
    let partition: BTreeSet<_> = report.shared.iter().chain(&report.legacy_only)
        .chain(&report.unassessed_legacy).copied().collect();
    assert_eq!(partition, observed.legacy);
    assert_eq!(partition.len(), report.shared.len() + report.legacy_only.len()
        + report.unassessed_legacy.len());
    report
}

#[test]
fn mixed_rules_share_one_legacy_observation_and_stable_keys() {
    let source = r#"fn f(db: Db, value: Option<u8>, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
    if value.is_some() { value.unwrap(); }
    validate(input); authorize(input);
}"#;
    let path = Path::new("src/service.rs");
    let report = compare(path, source);
    assert!(report.shared.contains(&(RAW_SQL_INTERP.id(), 2)), "{report:?}");
    assert!(report.shared.contains(&("P-CHECK-THEN-UNWRAP", 3)));
    assert!(report.shared.contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4)));
    assert!(report.multiple_evidence.contains(&(("P-RUST-IGNORED-VALIDATION-RESULT", 4), 2)));
    assert_eq!(report, compare(path, source));
}

#[test]
fn malformed_source_retains_legacy_fallback_as_unassessed() {
    let source = "fn f(value: Option<u8>) {\nif value.is_some() { value.unwrap(); }\n";
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.parse_failed && report.sql_incomplete && report.validation_incomplete);
    assert!(report.unassessed_legacy.contains(&("P-CHECK-THEN-UNWRAP", 2)), "{report:?}");
    assert!(report.legacy_only.is_empty());
}

#[test]
fn groups_keep_independent_exclusions() {
    let source = r#"fn f(db: Db, value: Option<u8>, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
    if value.is_some() { value.unwrap(); }
    validate(input);
}"#;
    let report = compare(Path::new("src/vendored/service.rs"), source);
    assert!(report.shared.contains(&(RAW_SQL_INTERP.id(), 2)));
    assert!(report.shared.contains(&("P-CHECK-THEN-UNWRAP", 3)));
    assert!(report.excluded.contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4)));
    let report = compare(Path::new("src/migrations/m20260101_test.rs"), source);
    assert!(report.excluded.contains(&(RAW_SQL_INTERP.id(), 2)));
    assert!(report.shared.contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4)));
}

// An intentionally fixed initial corpus, not a claim of repository-wide
// coverage. Read current checkout bytes and print deterministic per-file
// deltas. Missing or oversized inputs are errors rather than silent skips.
const CORPUS: &[&str] = &[
    "crates/libs/rustok-outbox-storage/src/transactional.rs",
    "crates/modules/rustok-taxonomy/src/category_delete.rs",
    "crates/modules/rustok-taxonomy/src/category_presentation.rs",
    "crates/modules/rustok-taxonomy/src/migrations/m20260812_000008_add_route_key_registry.rs",
    "crates/utils/rustok-doctor/tests/logic.rs",
];

#[test]
#[ignore = "explicit repository corpus review; inspect every reported delta"]
fn compare_selected_repository_corpus() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for relative in CORPUS {
        let path = workspace.join(relative);
        let size = std::fs::metadata(&path).expect("selected corpus file").len();
        assert!(size <= 500_000, "oversized corpus file: {relative}");
        let original = std::fs::read_to_string(&path).expect("selected UTF-8 corpus file");
        assert!(original.len() <= 500_000, "oversized corpus file: {relative}");
        let report = compare(Path::new(relative), &original);
        println!("{relative}: {report:#?}");
    }
}
