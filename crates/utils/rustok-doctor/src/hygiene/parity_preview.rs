//! D04.3 test-only comparison. Never publishes or suppresses findings.
use std::{collections::{BTreeMap, BTreeSet}, ops::Range, path::Path};

use crate::catalog::rule::RAW_SQL_INTERP;

use super::{sql::flow_preview, validation_preview};

pub(super) type Key = (&'static str, usize);

/// Preserve original byte ranges alongside the projected comparison key.
/// A second location is evidence, not automatic equivalence to a finding.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Witness {
    pub(super) key: Key,
    pub(super) source: Range<usize>,
    pub(super) sink: Range<usize>,
    pub(super) excluded: bool,
}

fn ordered_witnesses(witnesses: &mut [Witness]) {
    witnesses.sort_by_key(|value| (value.key, value.source.start, value.source.end,
        value.sink.start, value.sink.end, value.excluded));
}

fn alternate_anchors(original: &str, witnesses: &[Witness],
    missing: &BTreeSet<Key>, added: &BTreeSet<Key>) -> BTreeSet<(Key, Key)> {
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1)).collect();
    let line_at = |offset| starts.partition_point(|start| *start <= offset);
    let mut hints = BTreeSet::new();
    for witness in witnesses {
        if witness.excluded || !added.contains(&witness.key) { continue; }
        for offset in [witness.source.start, witness.sink.start] {
            let alternate = (witness.key.0, line_at(offset));
            if alternate != witness.key && missing.contains(&alternate) {
                hints.insert((alternate, witness.key));
            }
        }
    }
    hints
}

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
    witnesses: Vec<Witness>,
    possible_anchor_deltas: BTreeSet<(Key, Key)>,
    conditional_sql: Vec<usize>,
    conditional_validation: BTreeSet<Key>,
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

// Test-only cutover rehearsal. Approval is explicit per rule; this
// conservative first contract permits exact observed parity only. Actual
// approval additionally needs corpus review and verified runtime contracts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Producer {
    Legacy,
    Preview,
}

impl Report {
    fn rehearsal(&self, approved: &BTreeSet<&str>) -> (BTreeMap<&'static str, Producer>, BTreeSet<Key>) {
        let mut producers = BTreeMap::new();
        let mut selected = BTreeSet::new();
        for rule in std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES) {
            let incomplete = self.parse_failed || if rule == RAW_SQL_INTERP.id() {
                self.sql_incomplete
            } else {
                self.validation_incomplete
            };
            let has_delta = self.legacy_only.iter().chain(&self.unassessed_legacy)
                .chain(&self.preview_only).any(|(id, _)| *id == rule);
            let conditional = if rule == RAW_SQL_INTERP.id() {
                !self.conditional_sql.is_empty()
            } else {
                self.conditional_validation.iter().any(|(id, _)| *id == rule)
            };
            let multiple = self.multiple_evidence.iter().any(|((id, _), _)| *id == rule);
            let producer = if approved.contains(rule) && !incomplete && !has_delta && !conditional && !multiple {
                Producer::Preview
            } else {
                Producer::Legacy
            };
            producers.insert(rule, producer);
            // One owner per rule. Never union old and new occurrences.
            // Shared keys are present in either owner.
            selected.extend(self.shared.iter().copied().filter(|(id, _)| *id == rule));
            match producer {
                Producer::Legacy => selected.extend(self.legacy_only.iter().chain(&self.unassessed_legacy)
                    .copied().filter(|(id, _)| *id == rule)),
                Producer::Preview => selected.extend(self.preview_only.iter().copied()
                    .filter(|(id, _)| *id == rule)),
            }
        }
        (producers, selected)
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
            report.witnesses.extend(sql.witnesses);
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
    report.conditional_validation = validation.conditional;
    report.shared.extend(validation.shared);
    report.record_missing(validation.legacy_only, validation.incomplete);
    report.preview_only.extend(validation.preview_only);
    report.excluded.extend(validation.excluded);
    report.multiple_evidence.extend(validation.multiple_evidence);
    report.witnesses.extend(validation.witnesses);
    report.multiple_evidence.sort_unstable();
    ordered_witnesses(&mut report.witnesses);
    // Hints never move keys between categories, including incomplete groups.
    let missing = report.legacy_only.union(&report.unassessed_legacy).copied().collect();
    report.possible_anchor_deltas = alternate_anchors(original, &report.witnesses,
        &missing, &report.preview_only);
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
    "apps/server/src/services/auth_lifecycle.rs",
    "crates/libs/rustok-outbox-storage/src/consumers.rs",
    "crates/libs/rustok-outbox-storage/src/drain.rs",
    "crates/libs/rustok-outbox-storage/src/idempotency.rs",
    "crates/libs/rustok-outbox-storage/src/migration.rs",
    "crates/libs/rustok-outbox-storage/src/replay_audit.rs",
    "crates/libs/rustok-outbox-storage/src/transactional.rs",
    "crates/modules/rustok-taxonomy/src/category_delete.rs",
    "crates/modules/rustok-taxonomy/src/category_presentation.rs",
    "crates/modules/rustok-taxonomy/src/owner_category_sync.rs",
    "crates/modules/rustok-taxonomy/src/migrations/m20260812_000008_add_route_key_registry.rs",
    "crates/utils/rustok-doctor/tests/logic.rs",
];

// Corpus-wide readiness is distinct from per-file rehearsal. A ready row
// still requires manual review, scoped verification and explicit approval.
#[derive(Debug, Default, PartialEq, Eq)]
struct CorpusRow {
    shared: usize,
    non_control_shared: usize,
    legacy_only: usize,
    unassessed: usize,
    preview_only: usize,
    excluded: usize,
    conditional: usize,
    multiple: usize,
    incomplete_files: usize,
}

impl CorpusRow {
    fn observe(&mut self, rule: &'static str, report: &Report, control: bool) {
        let count = |keys: &BTreeSet<Key>| keys.iter().filter(|(id, _)| *id == rule).count();
        let shared = count(&report.shared);
        self.shared += shared;
        if !control { self.non_control_shared += shared; }
        self.legacy_only += count(&report.legacy_only);
        self.unassessed += count(&report.unassessed_legacy);
        self.preview_only += count(&report.preview_only);
        self.excluded += count(&report.excluded);
        let sql = rule == RAW_SQL_INTERP.id();
        self.conditional += if sql { report.conditional_sql.len() } else {
            count(&report.conditional_validation)
        };
        self.multiple += report.multiple_evidence.iter()
            .filter(|((id, _), _)| *id == rule).count();
        self.incomplete_files += usize::from(report.parse_failed
            || if sql { report.sql_incomplete } else { report.validation_incomplete });
    }

    fn blockers(&self) -> Vec<&'static str> {
        let mut blockers = Vec::new();
        if self.non_control_shared == 0 { blockers.push("no non-control shared positive"); }
        if self.legacy_only != 0 { blockers.push("legacy-only keys"); }
        if self.unassessed != 0 { blockers.push("unassessed legacy keys"); }
        if self.preview_only != 0 { blockers.push("preview-only keys"); }
        if self.conditional != 0 { blockers.push("conditional evidence"); }
        if self.multiple != 0 { blockers.push("multiple witnesses"); }
        if self.incomplete_files != 0 { blockers.push("incomplete files"); }
        blockers
    }
}

#[test]
#[ignore = "explicit repository corpus review; inspect every reported delta"]
fn compare_selected_repository_corpus() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut totals = BTreeMap::new();
    for rule in std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES) {
        totals.insert(rule, CorpusRow::default());
    }
    for relative in CORPUS {
        let path = workspace.join(relative);
        let size = std::fs::metadata(&path).expect("selected corpus file").len();
        assert!(size <= 500_000, "oversized corpus file: {relative}");
        let original = std::fs::read_to_string(&path).expect("selected UTF-8 corpus file");
        assert!(original.len() <= 500_000, "oversized corpus file: {relative}");
        let report = compare(Path::new(relative), &original);
        println!("{relative}: {report:#?}");
        // Explicit test-path control cannot establish non-control coverage.
        // Non-control matches are still candidates, not verified defects.
        let control = relative.starts_with("crates/utils/rustok-doctor/tests/");
        for (&rule, row) in &mut totals {
            row.observe(rule, &report, control);
        }
    }
    for (rule, row) in totals {
        let blockers = row.blockers();
        let status = if blockers.is_empty() { "ready for review" } else { "blocked" };
        println!("{rule}: {row:?}; {status}; blockers={blockers:?}");
    }
    println!("Observation only: no production approval; review every per-file witness and exclusion.");
}

#[test]
fn alternate_anchor_hints_do_not_merge_or_hide_semantic_deltas() {
    let source = "guard();\noperation();\nother();\n";
    let key = ("P-RUST-STALE-VALIDATION", 2);
    let old = ("P-RUST-STALE-VALIDATION", 1);
    let missing = BTreeSet::from([old, ("P-RUST-STALE-VALIDATION", 3)]);
    let added = BTreeSet::from([key]);
    let witnesses = [Witness {
        key, source: 0..7, sink: 9..20, excluded: false,
    }];
    assert_eq!(alternate_anchors(source, &witnesses, &missing, &added),
        BTreeSet::from([(old, key)]));
    assert_eq!(missing.len(), 2);
    assert_eq!(added.len(), 1);
}

#[test]
fn mixed_report_retains_actual_source_witnesses() {
    let source = r#"fn f(db: Db, value: Option<u8>, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
    if value.is_some() { value.unwrap(); }
}"#;
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.witnesses.iter().any(|witness|
        witness.key.0 == RAW_SQL_INTERP.id()
        && source[witness.source.clone()].contains("format!")
        && &source[witness.sink.clone()] == "execute_unprepared"));
    assert!(report.witnesses.iter().any(|witness|
        witness.key.0 == "P-CHECK-THEN-UNWRAP"
        && &source[witness.source.clone()] == "value.is_some()"
        && &source[witness.sink.clone()] == "unwrap"));
}

#[test]
fn invalid_format_replacement_does_not_turn_fallback_into_confirmed_loss() {
    let source = r#"fn f(db: Db, input: i32) {
    let mut sql = ::std::format!("SELECT {}", input);
    sql = ::std::format!("{missing:unsupported}");
    db.execute_unprepared(&sql);
}"#;
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.sql_incomplete);
    assert!(report.legacy_only.iter().all(|(rule, _)| *rule != RAW_SQL_INTERP.id()));
    assert!(report.witnesses.iter().any(|witness|
        witness.key.0 == RAW_SQL_INTERP.id()
        && source[witness.source.clone()].contains("SELECT")));
}

#[test]
fn conditional_validation_is_not_conflated_with_scope_exclusion() {
    let source = r#"#[cfg(feature = "extra")]
fn f(input: Input) { validate(input); }
fn g(input: Input) { validate(input); }"#;
    let key = ("P-RUST-IGNORED-VALIDATION-RESULT", 2);
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.conditional_validation.contains(&key));
    assert!(!report.conditional_validation.contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 3)));
    let excluded = compare(Path::new("tests/service.rs"), source);
    assert!(excluded.excluded.contains(&key));
    assert!(excluded.conditional_validation.is_empty());
}

#[test]
fn cutover_rehearsal_requires_approval_and_exact_complete_parity() {
    let sql = RAW_SQL_INTERP.id();
    let guard = "P-CHECK-THEN-UNWRAP";
    let ignored = "P-RUST-IGNORED-VALIDATION-RESULT";
    let mut report = Report {
        shared: BTreeSet::from([(sql, 2), (guard, 3), (ignored, 4)]),
        ..Report::default()
    };
    let (owners, keys) = report.rehearsal(&BTreeSet::new());
    assert_eq!(owners.len(), 9);
    assert!(owners.values().all(|owner| *owner == Producer::Legacy));
    assert_eq!(keys, report.shared);
    let approved = BTreeSet::from([sql, guard, ignored]);
    let (owners, keys) = report.rehearsal(&approved);
    assert_eq!(owners[sql], Producer::Preview);
    assert_eq!(owners[guard], Producer::Preview);
    assert_eq!(keys, report.shared);
    report.sql_incomplete = true;
    report.unassessed_legacy.insert((sql, 5));
    report.preview_only.insert((sql, 6));
    report.conditional_validation.insert((guard, 3));
    report.multiple_evidence.push(((ignored, 4), 2));
    let (owners, keys) = report.rehearsal(&approved);
    assert_eq!(owners[sql], Producer::Legacy);
    assert_eq!(owners[guard], Producer::Legacy);
    assert_eq!(owners[ignored], Producer::Legacy);
    assert!(keys.contains(&(sql, 5)));
    assert!(!keys.contains(&(sql, 6)));
    assert_eq!(keys.len(), 4);
}

#[test]
fn parse_failure_rehearsal_preserves_all_legacy_keys_even_with_approval() {
    let source = "fn f(value: Option<u8>) {\nif value.is_some() { value.unwrap(); }\n";
    let path = Path::new("src/service.rs");
    let report = compare(path, source);
    let approved = std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES).collect();
    let (owners, keys) = report.rehearsal(&approved);
    assert!(owners.values().all(|owner| *owner == Producer::Legacy));
    assert_eq!(keys, Observed::scan(path, source).legacy);
}

#[test]
fn every_migrated_rule_retains_a_known_legacy_positive() {
    let cases = [
        (RAW_SQL_INTERP.id(), 2, r#"fn f(db: Db, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
}"#),
        ("P-CHECK-THEN-UNWRAP", 2, r#"fn f(value: Option<u8>) {
    if value.is_some() { value.unwrap(); }
}"#),
        ("P-RUST-INVERTED-RESULT-GUARD", 2, r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Ok(()); }
    Err(error)
}"#),
        ("P-RUST-IGNORED-VALIDATION-RESULT", 2, r#"fn f(input: Input) {
    validate(input);
}"#),
        ("P-RUST-VALIDATION-BEFORE-SUCCESS", 3, r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    Ok(())
}"#),
        ("P-RUST-GUARD-TARGET-MISMATCH", 3, r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    save(target)?;
    Ok(())
}"#),
        ("P-RUST-MUTATION-BEFORE-VALIDATION", 3, r#"fn f(input: Input) -> Result<(), E> {
    save(input)?;
    if !validate(input) { return Err(error); }
    Ok(())
}"#),
        ("P-RUST-VALIDATION-RESULT-REPLACED", 3, r#"fn f(input: Input) {
    let mut decision = validate(input);
    decision = true;
}"#),
        ("P-RUST-STALE-VALIDATION", 5, r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    let decision = validate(input);
    input = other;
    if !decision { return Err(error); }
    save(input)?;
    Ok(())
}"#),
    ];
    let mut covered = BTreeSet::new();
    let path = Path::new("src/service.rs");
    for (rule, line, source) in cases {
        assert!(covered.insert(rule), "duplicate fixture rule: {rule}");
        let report = compare(path, source);
        let key = (rule, line);
        assert!(report.shared.contains(&key), "{rule}: {report:?}");
        assert!(report.witnesses.iter().any(|witness|
            witness.key == key && !witness.excluded
            && source.get(witness.source.clone()).is_some_and(|value| !value.is_empty())
            && source.get(witness.sink.clone()).is_some_and(|value| !value.is_empty())),
            "{rule}: missing original evidence");
        assert_eq!(report, compare(path, source), "{rule}: nondeterministic report");
    }
    assert_eq!(covered, std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES).collect());
}

#[test]
fn corpus_readiness_rejects_vacuous_and_control_only_coverage() {
    let rule = RAW_SQL_INTERP.id();
    let mut row = CorpusRow::default();
    assert_eq!(row.blockers(), ["no non-control shared positive"]);
    let report = Report { shared: BTreeSet::from([(rule, 2)]), ..Report::default() };
    row.observe(rule, &report, true);
    assert_eq!(row.shared, 1);
    assert_eq!(row.blockers(), ["no non-control shared positive"]);
    row.observe(rule, &report, false);
    assert_eq!(row.non_control_shared, 1);
    assert!(row.blockers().is_empty());
}

#[test]
fn corpus_readiness_keeps_all_blockers_and_rule_groups_independent() {
    let sql = RAW_SQL_INTERP.id();
    let validation = "P-RUST-IGNORED-VALIDATION-RESULT";
    let report = Report {
        shared: BTreeSet::from([(sql, 2), (validation, 3)]),
        legacy_only: BTreeSet::from([(validation, 4)]),
        unassessed_legacy: BTreeSet::from([(validation, 5)]),
        preview_only: BTreeSet::from([(validation, 6)]),
        excluded: BTreeSet::from([(sql, 7)]),
        conditional_validation: BTreeSet::from([(validation, 3)]),
        multiple_evidence: vec![((validation, 3), 2)],
        validation_incomplete: true,
        ..Report::default()
    };
    let mut sql_row = CorpusRow::default();
    let mut validation_row = CorpusRow::default();
    sql_row.observe(sql, &report, false);
    validation_row.observe(validation, &report, false);
    assert_eq!(sql_row.excluded, 1);
    assert!(sql_row.blockers().is_empty());
    assert_eq!(validation_row.blockers(), ["legacy-only keys", "unassessed legacy keys",
        "preview-only keys", "conditional evidence", "multiple witnesses", "incomplete files"]);
    let failed = Report { parse_failed: true, ..Report::default() };
    sql_row.observe(sql, &failed, false);
    assert_eq!(sql_row.blockers(), ["incomplete files"]);
}

#[test]
fn every_migrated_rule_has_a_negative_comparison_control() {
    let cases = [
        (RAW_SQL_INTERP.id(), r#"fn f(db: Db, input: i32) {
    db.execute_prepared("SELECT * FROM items WHERE id = ?", input);
    db.execute_unprepared("SELECT 1");
}"#),
        ("P-CHECK-THEN-UNWRAP", r#"fn f(value: Option<u8>) {
    if let Some(item) = value { consume(item); }
}"#),
        ("P-RUST-INVERTED-RESULT-GUARD", r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Err(error); }
    Ok(())
}"#),
        ("P-RUST-IGNORED-VALIDATION-RESULT", r#"fn f(input: Input) -> Result<(), E> {
    validate(&input)?;
    Ok(())
}"#),
        ("P-RUST-VALIDATION-BEFORE-SUCCESS", r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    if !decision { return Err(error); }
    Ok(())
}"#),
        ("P-RUST-GUARD-TARGET-MISMATCH", r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    if !authorize(target) { return Err(error); }
    save(target)?;
    Ok(())
}"#),
        ("P-RUST-MUTATION-BEFORE-VALIDATION", r#"fn f(input: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    save(input)?;
    Ok(())
}"#),
        ("P-RUST-VALIDATION-RESULT-REPLACED", r#"fn f(input: Input) {
    let mut decision = validate(input);
    consume(decision);
    decision = true;
}"#),
        ("P-RUST-STALE-VALIDATION", r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = other;
    if !validate(input) { return Err(error); }
    save(input)?;
    Ok(())
}"#),
    ];
    let mut covered = BTreeSet::new();
    for (rule, source) in cases {
        assert!(covered.insert(rule), "duplicate negative control: {rule}");
        let report = compare(Path::new("src/service.rs"), source);
        assert!(!report.parse_failed, "{rule}: {report:?}");
        assert!(report.shared.iter().chain(&report.legacy_only)
            .chain(&report.unassessed_legacy).chain(&report.preview_only)
            .chain(&report.excluded).all(|(id, _)| *id != rule),
            "{rule}: unexpected finding: {report:?}");
        assert!(report.witnesses.iter().all(|witness| witness.key.0 != rule),
            "{rule}: unexpected witness: {report:?}");
        // A negative control is not a proof of total coverage. Incomplete
        // files must remain blocked even when neither producer has a key.
        let mut row = CorpusRow::default();
        row.observe(rule, &report, false);
        assert!(row.blockers().contains(&"no non-control shared positive"));
        if report.sql_incomplete && rule == RAW_SQL_INTERP.id()
            || report.validation_incomplete && rule != RAW_SQL_INTERP.id()
        {
            assert!(row.blockers().contains(&"incomplete files"));
        }
    }
    assert_eq!(covered, std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES).collect());
}
