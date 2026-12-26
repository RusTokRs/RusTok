//! D04.3 conservative per-rule comparison and full-record selection.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

use crate::catalog::rule::RAW_SQL_INTERP;

use super::{Finding, ScanFailure, sql::flow_preview, validation_preview};

pub(super) type Key = (&'static str, usize);
type LegacyOccurrence = (Option<usize>, Option<(Range<usize>, Range<usize>)>);

/// Preserve original byte ranges alongside the projected comparison key.
/// A second location is evidence, not automatic equivalence to a finding.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Witness {
    pub(super) key: Key,
    pub(super) source: Range<usize>,
    pub(super) sink: Range<usize>,
    pub(super) excluded: bool,
    pub(super) anchor: usize,
    pub(super) conditional: bool,
    // Some only for guarded-receiver evidence; None is not a safety claim.
    pub(super) guard_uncertain: Option<bool>,
}

impl Witness {
    fn has_valid_source(&self, original: &str, starts: &[usize]) -> bool {
        self.anchor < original.len()
            && original.is_char_boundary(self.anchor)
            && self.key.1 == starts.partition_point(|start| *start <= self.anchor)
            && [&self.source, &self.sink].into_iter().all(|range| {
                original
                    .get(range.clone())
                    .is_some_and(|text| !text.is_empty())
            })
    }
}

fn ordered_witnesses(witnesses: &mut [Witness]) {
    witnesses.sort_by_key(|value| {
        (
            value.key,
            value.source.start,
            value.source.end,
            value.sink.start,
            value.sink.end,
            value.excluded,
            value.anchor,
            value.conditional,
            value.guard_uncertain,
        )
    });
}

fn alternate_anchors(
    original: &str,
    witnesses: &[Witness],
    missing: &BTreeSet<Key>,
    added: &BTreeSet<Key>,
) -> BTreeSet<(Key, Key)> {
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let line_at = |offset| starts.partition_point(|start| *start <= offset);
    let mut hints = BTreeSet::new();
    for witness in witnesses {
        if witness.excluded || !added.contains(&witness.key) {
            continue;
        }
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
    legacy_multiple: BTreeMap<Key, usize>,
    legacy_anchors: BTreeMap<Key, Vec<Option<usize>>>,
    legacy_endpoints: BTreeMap<Key, Vec<LegacyOccurrence>>,
    pub(super) sql: BTreeSet<usize>,
    pub(super) lexical_guard: BTreeSet<usize>,
    pub(super) ast: BTreeSet<usize>,
    pub(super) parse_failed: bool,
}

impl Observed {
    #[cfg(test)]
    pub(super) fn scan(path: &Path, original: &str) -> Self {
        Self::scan_with_findings(path, original).0
    }

    #[cfg(test)]
    fn scan_with_findings(path: &Path, original: &str) -> (Self, Vec<Finding>) {
        let (observed, findings, _) = Self::scan_with_status(path, original, &BTreeSet::new());
        (observed, findings)
    }

    fn scan_with_status(
        path: &Path,
        original: &str,
        dev_only_crates: &BTreeSet<String>,
    ) -> (Self, Vec<Finding>, Option<ScanFailure>) {
        let mut result = Self {
            legacy: BTreeSet::new(),
            legacy_multiple: BTreeMap::new(),
            legacy_anchors: BTreeMap::new(),
            legacy_endpoints: BTreeMap::new(),
            sql: BTreeSet::new(),
            lexical_guard: BTreeSet::new(),
            ast: BTreeSet::new(),
            parse_failed: false,
        };
        let mut observed_occurrences = BTreeMap::<Key, usize>::new();
        let (findings, parse_error) = super::scan_crate_source_observed(
            path,
            original,
            dev_only_crates,
            true,
            |line, sql, guard, ast| {
                if sql {
                    result.sql.insert(line);
                }
                if guard {
                    result.lexical_guard.insert(line);
                }
                if ast {
                    result.ast.insert(line);
                }
            },
            |line, rule, anchor, endpoints| {
                if rule == RAW_SQL_INTERP.id() || validation_preview::RULES.contains(&rule) {
                    *observed_occurrences.entry((rule, line)).or_insert(0) += 1;
                    result
                        .legacy_anchors
                        .entry((rule, line))
                        .or_default()
                        .push(anchor);
                    result
                        .legacy_endpoints
                        .entry((rule, line))
                        .or_default()
                        .push((anchor, endpoints));
                }
            },
        );
        for finding in findings.iter().filter(|finding| {
            finding.pattern_id == RAW_SQL_INTERP.id()
                || validation_preview::RULES.contains(&finding.pattern_id)
        }) {
            let key = (finding.pattern_id, finding.line);
            result.legacy.insert(key);
            *result.legacy_multiple.entry(key).or_insert(0) += 1;
        }
        for (key, count) in observed_occurrences {
            let observed = result.legacy_multiple.entry(key).or_insert(0);
            *observed = (*observed).max(count);
        }
        result.legacy_multiple.retain(|_, count| *count > 1);
        result.parse_failed = parse_error.is_some();
        (result, findings, parse_error)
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
    legacy_multiple: BTreeMap<Key, usize>,
    multiple_sql_origins: BTreeSet<Key>,
    uncertain_guards: BTreeSet<Key>,
    witnesses: Vec<Witness>,
    possible_anchor_deltas: BTreeSet<(Key, Key)>,
    // Shared line keys can still refer to distinct primary occurrences.
    anchor_deltas: BTreeMap<Key, (Vec<Option<usize>>, Vec<usize>)>,
    endpoint_deltas: BTreeMap<Key, Vec<LegacyOccurrence>>,
    conditional_sql: Vec<usize>,
    conditional_validation: BTreeSet<Key>,
    split_sql_anchors: Vec<(usize, usize)>,
    sql_incomplete: bool,
    validation_incomplete: bool,
    sql_incomplete_stages: BTreeSet<&'static str>,
    sql_incomplete_lines: BTreeSet<usize>,
    validation_incomplete_stages: BTreeSet<&'static str>,
    parse_failed: bool,
    invalid_comparison: bool,
}

impl Report {
    // Validate the actual original bytes before projecting evidence to a
    // rule/line. Keep sink multiplicity distinct from multiple SQL origins.
    fn reconcile_witnesses(&mut self, original: &str) {
        let starts: Vec<_> = std::iter::once(0)
            .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        let mut eligible = BTreeSet::new();
        let mut excluded = BTreeSet::new();
        let mut sql_origins = BTreeMap::<_, BTreeSet<_>>::new();
        for witness in &self.witnesses {
            if !witness.has_valid_source(original, &starts) {
                self.invalid_comparison = true;
                continue;
            }
            if witness.excluded {
                excluded.insert(witness.key);
                continue;
            }
            eligible.insert(witness.key);
            if witness.guard_uncertain == Some(true) {
                self.uncertain_guards.insert(witness.key);
            }
            if witness.key.0 == RAW_SQL_INTERP.id() {
                sql_origins
                    .entry((witness.key, witness.sink.start, witness.sink.end))
                    .or_default()
                    .insert((witness.source.start, witness.source.end));
            }
        }
        self.multiple_sql_origins = sql_origins
            .into_iter()
            .filter(|(_, origins)| origins.len() > 1)
            .map(|((key, _, _), _)| key)
            .collect();
        self.invalid_comparison |= eligible
            != self.shared.union(&self.preview_only).copied().collect()
            || excluded != self.excluded;
        let conditional: BTreeSet<_> = self
            .witnesses
            .iter()
            .filter(|witness| !witness.excluded && witness.conditional)
            .map(|witness| witness.key)
            .collect();
        self.invalid_comparison |= conditional
            != self
                .conditional_validation
                .iter()
                .copied()
                .chain(
                    self.conditional_sql
                        .iter()
                        .map(|line| (RAW_SQL_INTERP.id(), *line)),
                )
                .collect();
    }

    fn reconcile_anchors(&mut self, observed: &Observed) {
        self.anchor_deltas.clear();
        for &key in &self.shared {
            let mut legacy = observed
                .legacy_anchors
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let mut preview: Vec<_> = self
                .witnesses
                .iter()
                .filter(|witness| witness.key == key && !witness.excluded)
                .map(|witness| witness.anchor)
                .collect();
            legacy.sort_unstable();
            preview.sort_unstable();
            // Lexical reporters emit at most the first matched anchor per line.
            // Multiple origins/sinks remain separate blockers; repeated witnesses
            // of one lexical anchor do not manufacture another occurrence.
            if key.0 == RAW_SQL_INTERP.id() || key.0 == "P-CHECK-THEN-UNWRAP" {
                preview.dedup();
            }
            if legacy.is_empty() || !legacy.iter().copied().eq(preview.iter().copied().map(Some)) {
                self.anchor_deltas.insert(key, (legacy, preview));
            }
        }
    }

    // A legacy statement may enclose the preview expression. Require both
    // endpoints of one occurrence, not merely equal projected line/anchor.
    // Containment is syntactic compatibility, not resolved semantic identity.
    fn reconcile_endpoints(&mut self, observed: &Observed) {
        self.endpoint_deltas.clear();
        let contains = |outer: &Range<usize>, inner: &Range<usize>| {
            outer.start <= inner.start && inner.end <= outer.end && inner.start < inner.end
        };
        for &key in &self.shared {
            let legacy = observed
                .legacy_endpoints
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let preview: Vec<_> = self
                .witnesses
                .iter()
                .filter(|w| w.key == key && !w.excluded)
                .collect();
            let matches = |entry: &LegacyOccurrence, witness: &Witness| {
                entry.0 == Some(witness.anchor)
                    && entry.1.as_ref().is_some_and(|(source, sink)| {
                        contains(source, &witness.source) && contains(sink, &witness.sink)
                    })
            };
            if legacy.is_empty()
                || legacy.len() != preview.len()
                || legacy
                    .iter()
                    .any(|entry| preview.iter().filter(|w| matches(entry, w)).count() != 1)
                || preview
                    .iter()
                    .any(|w| legacy.iter().filter(|entry| matches(entry, w)).count() != 1)
            {
                self.endpoint_deltas.insert(key, legacy);
            }
        }
    }

    fn record_missing(&mut self, keys: impl IntoIterator<Item = Key>, incomplete: bool) {
        if incomplete {
            self.unassessed_legacy.extend(keys);
        } else {
            self.legacy_only.extend(keys);
        }
    }
}

// Cutover selection. Approval is explicit per rule; this
// conservative first contract permits exact observed parity only. Actual
// approval additionally needs corpus review and verified runtime contracts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Producer {
    Legacy,
    Preview,
}

impl Report {
    fn rehearsal(
        &self,
        approved: &BTreeSet<&str>,
    ) -> (BTreeMap<&'static str, Producer>, BTreeSet<Key>) {
        let mut producers = BTreeMap::new();
        let mut selected = BTreeSet::new();
        for rule in std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES) {
            let incomplete = self.invalid_comparison
                || self.parse_failed
                || if rule == RAW_SQL_INTERP.id() {
                    self.sql_incomplete
                } else {
                    self.validation_incomplete
                };
            let has_delta = self
                .legacy_only
                .iter()
                .chain(&self.unassessed_legacy)
                .chain(&self.preview_only)
                .any(|(id, _)| *id == rule)
                || self.anchor_deltas.keys().any(|(id, _)| *id == rule)
                || self.endpoint_deltas.keys().any(|(id, _)| *id == rule);
            let conditional = if rule == RAW_SQL_INTERP.id() {
                !self.conditional_sql.is_empty()
            } else {
                self.conditional_validation
                    .iter()
                    .any(|(id, _)| *id == rule)
            };
            let multiple = self
                .multiple_evidence
                .iter()
                .any(|((id, _), _)| *id == rule)
                || self.legacy_multiple.keys().any(|(id, _)| *id == rule)
                || self.multiple_sql_origins.iter().any(|(id, _)| *id == rule);
            let uncertain = self.uncertain_guards.iter().any(|(id, _)| *id == rule);
            let producer = if approved.contains(rule)
                && !incomplete
                && !has_delta
                && !conditional
                && !multiple
                && !uncertain
            {
                Producer::Preview
            } else {
                Producer::Legacy
            };
            producers.insert(rule, producer);
            // One owner per rule. Never union old and new occurrences.
            // Shared keys are present in either owner.
            selected.extend(self.shared.iter().copied().filter(|(id, _)| *id == rule));
            match producer {
                Producer::Legacy => selected.extend(
                    self.legacy_only
                        .iter()
                        .chain(&self.unassessed_legacy)
                        .copied()
                        .filter(|(id, _)| *id == rule),
                ),
                Producer::Preview => selected.extend(
                    self.preview_only
                        .iter()
                        .copied()
                        .filter(|(id, _)| *id == rule),
                ),
            }
        }
        (producers, selected)
    }
}

// The next integration boundary is the full public record, not its key.
// Retain the original Finding as compatibility payload and attach a preview
// witness only after a complete, bijective rule handoff. This internal
// result does not introduce a new public evidence kind.
fn rehearse_findings<'a>(
    report: &'a Report,
    findings: &'a [Finding],
    approved: &BTreeSet<&str>,
) -> (
    BTreeMap<&'static str, Producer>,
    Vec<(&'a Finding, Option<&'a Witness>)>,
) {
    let (mut owners, selected) = report.rehearsal(approved);
    let mut public_counts = BTreeMap::<Key, usize>::new();
    for finding in findings {
        *public_counts
            .entry((finding.pattern_id, finding.line))
            .or_default() += 1;
    }
    let mut candidates = BTreeMap::<Key, Vec<&Witness>>::new();
    for witness in report.witnesses.iter().filter(|witness| !witness.excluded) {
        candidates.entry(witness.key).or_default().push(witness);
    }
    for (&rule, owner) in &mut owners {
        if *owner != Producer::Preview {
            continue;
        }
        let expected: BTreeSet<_> = selected
            .iter()
            .copied()
            .filter(|(id, _)| *id == rule)
            .collect();
        let actual: BTreeSet<_> = public_counts
            .keys()
            .copied()
            .filter(|(id, _)| *id == rule)
            .collect();
        let available: BTreeSet<_> = candidates
            .keys()
            .copied()
            .filter(|(id, _)| *id == rule)
            .collect();
        if expected != actual
            || expected != available
            || expected.iter().any(|key| {
                public_counts.get(key) != Some(&1) || candidates.get(key).map(Vec::len) != Some(1)
            })
        {
            *owner = Producer::Legacy;
        }
    }
    // Keep ordering and every public field, including unselected rules
    // and multiple legacy occurrences. Never merge the two producers.
    let records = findings
        .iter()
        .map(|finding| {
            let key = (finding.pattern_id, finding.line);
            let witness = if owners.get(key.0) == Some(&Producer::Preview) {
                candidates
                    .get(&key)
                    .and_then(|entries| entries.first())
                    .copied()
            } else {
                None
            };
            (finding, witness)
        })
        .collect();
    (owners, records)
}

// Independently project each approved rule, then compare every public field.
// Fail atomically for that rule, leaving other approved rules independent.
fn rehearse_records(
    path: &Path,
    original: &str,
    report: &Report,
    findings: &[Finding],
    approved: &BTreeSet<&str>,
) -> (BTreeMap<&'static str, Producer>, Vec<Finding>) {
    let (mut owners, _) = rehearse_findings(report, findings, approved);
    let mut replacements = BTreeMap::<Key, Finding>::new();
    for (&rule, owner) in &mut owners {
        if *owner != Producer::Preview {
            continue;
        }
        let projected = if rule == RAW_SQL_INTERP.id() {
            flow_preview::project_findings(path, original, &report.witnesses)
        } else {
            validation_preview::project_findings(path, original, rule, &report.witnesses)
        };
        let Some(projected) = projected else {
            *owner = Producer::Legacy;
            continue;
        };
        let mut by_line: BTreeMap<_, _> = projected.into_iter().map(|f| (f.line, f)).collect();
        let mut staged = Vec::new();
        let mut matches = true;
        for legacy in findings.iter().filter(|f| f.pattern_id == rule) {
            let Some(candidate) = by_line.remove(&legacy.line) else {
                matches = false;
                break;
            };
            if &candidate != legacy {
                matches = false;
                break;
            }
            staged.push(candidate);
        }
        if !matches || !by_line.is_empty() {
            *owner = Producer::Legacy;
            continue;
        }
        for candidate in staged {
            replacements.insert((candidate.pattern_id, candidate.line), candidate);
        }
    }
    let selected = findings
        .iter()
        .map(|legacy| {
            replacements
                .remove(&(legacy.pattern_id, legacy.line))
                .unwrap_or_else(|| legacy.clone())
        })
        .collect();
    (owners, selected)
}

#[cfg(test)]
fn rehearse_sql_records(
    path: &Path,
    original: &str,
    report: &Report,
    findings: &[Finding],
    approved: &BTreeSet<&str>,
) -> (Producer, Vec<Finding>) {
    let sql_only = approved
        .iter()
        .copied()
        .filter(|rule| *rule == RAW_SQL_INTERP.id())
        .collect();
    let (owners, records) = rehearse_records(path, original, report, findings, &sql_only);
    (owners[RAW_SQL_INTERP.id()], records)
}

#[cfg(test)]
fn compare(path: &Path, original: &str) -> Report {
    let report = compare_observed(original, &Observed::scan(path, original));
    assert!(!report.invalid_comparison, "invalid comparison: {report:?}");
    report
}

pub(super) fn scan_with_approval(
    path: &Path,
    original: &str,
    dev_only_crates: &BTreeSet<String>,
    approved: &[&str],
) -> (Vec<Finding>, Option<ScanFailure>) {
    let (observed, findings, status) = Observed::scan_with_status(path, original, dev_only_crates);
    if observed.parse_failed {
        return (findings, status);
    }
    let report = compare_observed(original, &observed);
    if report.invalid_comparison {
        return (findings, status);
    }
    let (_, selected) = rehearse_records(
        path,
        original,
        &report,
        &findings,
        &approved.iter().copied().collect(),
    );
    (selected, status)
}

fn compare_observed(original: &str, observed: &Observed) -> Report {
    let mut report = Report {
        parse_failed: observed.parse_failed,
        legacy_multiple: observed.legacy_multiple.clone(),
        ..Report::default()
    };
    let sql_rule = RAW_SQL_INTERP.id();
    match flow_preview::compare_observed(original, observed) {
        Ok(sql) => {
            report.sql_incomplete = sql.incomplete;
            report.sql_incomplete_stages = sql.incomplete_stages;
            report.sql_incomplete_lines = sql.incomplete_path_lines.into_iter().collect();
            report
                .shared
                .extend(sql.shared.into_iter().map(|line| (sql_rule, line)));
            report.record_missing(
                sql.legacy_only.into_iter().map(|line| (sql_rule, line)),
                sql.incomplete,
            );
            report
                .preview_only
                .extend(sql.preview_only.into_iter().map(|line| (sql_rule, line)));
            report.excluded.extend(
                sql.excluded_preview_lines
                    .into_iter()
                    .map(|line| (sql_rule, line)),
            );
            report.multiple_evidence.extend(
                sql.multiple_preview_sinks
                    .into_iter()
                    .map(|(line, count)| ((sql_rule, line), count)),
            );
            report.witnesses.extend(sql.witnesses);
            report.conditional_sql = sql.conditional_lines;
            report.split_sql_anchors = sql.split_call_lines;
        }
        Err(_) => {
            report.parse_failed = true;
            report.sql_incomplete = true;
            report.sql_incomplete_stages.insert("syntax-parse");
            report.record_missing(
                observed
                    .legacy
                    .iter()
                    .copied()
                    .filter(|(rule, _)| *rule == sql_rule),
                true,
            );
        }
    }
    let validation = validation_preview::compare_observed(original, observed);
    report.validation_incomplete = validation.incomplete;
    report.validation_incomplete_stages = validation.incomplete_stages;
    report.conditional_validation = validation.conditional;
    report.shared.extend(validation.shared);
    report.record_missing(validation.legacy_only, validation.incomplete);
    report.preview_only.extend(validation.preview_only);
    report.excluded.extend(validation.excluded);
    report
        .multiple_evidence
        .extend(validation.multiple_evidence);
    report.witnesses.extend(validation.witnesses);
    report.multiple_evidence.sort_unstable();
    ordered_witnesses(&mut report.witnesses);
    report.reconcile_witnesses(original);
    report.reconcile_anchors(observed);
    report.reconcile_endpoints(observed);
    // Hints never move keys between categories, including incomplete groups.
    let missing = report
        .legacy_only
        .union(&report.unassessed_legacy)
        .copied()
        .collect();
    report.possible_anchor_deltas =
        alternate_anchors(original, &report.witnesses, &missing, &report.preview_only);
    // Comparison must partition all old keys exactly once, not just count
    // them. The fixture report has no authority to remove a public finding.
    let partition: BTreeSet<_> = report
        .shared
        .iter()
        .chain(&report.legacy_only)
        .chain(&report.unassessed_legacy)
        .copied()
        .collect();
    report.invalid_comparison |= partition != observed.legacy
        || partition.len()
            != report.shared.len() + report.legacy_only.len() + report.unassessed_legacy.len();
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
    assert!(
        report.shared.contains(&(RAW_SQL_INTERP.id(), 2)),
        "{report:?}"
    );
    assert!(report.shared.contains(&("P-CHECK-THEN-UNWRAP", 3)));
    assert!(
        report
            .shared
            .contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4))
    );
    assert!(
        report
            .multiple_evidence
            .contains(&(("P-RUST-IGNORED-VALIDATION-RESULT", 4), 2))
    );
    assert_eq!(report, compare(path, source));
}

#[test]
fn malformed_source_retains_legacy_fallback_as_unassessed() {
    let source = "fn f(value: Option<u8>) {\nif value.is_some() { value.unwrap(); }\n";
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.parse_failed && report.sql_incomplete && report.validation_incomplete);
    assert!(report.sql_incomplete_stages.contains("syntax-parse"));
    assert!(report.validation_incomplete_stages.contains("syntax-parse"));
    assert!(
        report
            .unassessed_legacy
            .contains(&("P-CHECK-THEN-UNWRAP", 2)),
        "{report:?}"
    );
    assert!(report.legacy_only.is_empty());
}

#[test]
fn production_duplicate_insert_guard_is_reported_incomplete() {
    // This production duplicate check uses the Option returned by
    // HashMap::insert. Keep it outside aggregate parity totals so its
    // unresolved guarded-sink receiver cannot block unrelated rules, while
    // asserting that the preview reports the incomplete stage explicitly.
    let relative_path = Path::new("crates/modules/rustok-navigation/src/translation_target.rs");
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let source = std::fs::read_to_string(workspace_root.join(relative_path))
        .expect("production incomplete-analysis control must be readable");

    let report = compare(relative_path, &source);

    assert!(report.validation_incomplete, "{report:#?}");
    assert!(
        report
            .validation_incomplete_stages
            .contains("guarded-sink-receiver-unresolved"),
        "{report:#?}"
    );
    assert!(!report.parse_failed, "{report:#?}");
    assert!(!report.invalid_comparison, "{report:#?}");
    assert!(report.shared.is_empty(), "{report:#?}");
    assert!(report.unassessed_legacy.is_empty(), "{report:#?}");

    // Even explicit rehearsal approval cannot replace an incomplete group.
    let approved: BTreeSet<_> = validation_preview::RULES.into_iter().collect();
    let (owners, _) = report.rehearsal(&approved);
    for rule in approved {
        assert_eq!(owners[rule], Producer::Legacy, "{rule}: {report:#?}");
    }
    let dependencies = BTreeSet::new();
    assert_eq!(
        super::scan_with_approved_dataflow(
            relative_path,
            &source,
            &dependencies,
            &validation_preview::RULES,
        ),
        super::scan_crate_source_with_status(relative_path, &source, &dependencies),
    );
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
    assert!(
        report
            .excluded
            .contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4))
    );
    // A migration-only path must not also match the test-file suffix.
    let report = compare(
        Path::new("src/migrations/m20260101_create_table.rs"),
        source,
    );
    assert!(
        report.excluded.contains(&(RAW_SQL_INTERP.id(), 2)),
        "{report:?}"
    );
    assert!(
        report
            .shared
            .contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4)),
        "{report:?}"
    );
    let report = compare(Path::new("src/migrations/m20260101_test.rs"), source);
    assert!(
        report.excluded.contains(&(RAW_SQL_INTERP.id(), 2)),
        "{report:?}"
    );
    assert!(
        report
            .excluded
            .contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 4)),
        "{report:?}"
    );
    assert!(
        report.excluded.contains(&("P-CHECK-THEN-UNWRAP", 3)),
        "{report:?}"
    );
    assert!(report.shared.is_empty(), "{report:?}");
}

// An intentionally fixed initial corpus, not a claim of repository-wide
// coverage. Read current checkout bytes and print deterministic per-file
// deltas. Missing or oversized inputs are errors rather than silent skips.
#[cfg(test)]
const CORPUS: &[&str] = &[
    "apps/server/src/services/auth_email_verification.rs",
    "apps/server/src/services/auth_lifecycle.rs",
    "apps/server/src/services/oauth_token_service.rs",
    "crates/libs/rustok-outbox-storage/src/consumers.rs",
    "crates/libs/rustok-outbox-storage/src/drain.rs",
    "crates/libs/rustok-outbox-storage/src/idempotency.rs",
    "crates/libs/rustok-outbox-storage/src/migration.rs",
    "crates/libs/rustok-outbox-storage/src/replay_audit.rs",
    "crates/libs/rustok-outbox-storage/src/transactional.rs",
    "crates/modules/rustok-auth/src/validation.rs",
    "crates/modules/rustok-forum/src/services/widget_contract.rs",
    "crates/modules/rustok-modules/src/publish_validation.rs",
    "crates/modules/rustok-rbac/src/services/permission_authorizer.rs",
    "crates/modules/rustok-rbac/src/services/permission_policy.rs",
    "crates/modules/rustok-taxonomy/src/category_delete.rs",
    "crates/modules/rustok-taxonomy/src/category_presentation.rs",
    "crates/modules/rustok-taxonomy/src/migrations/m20260812_000008_add_route_key_registry.rs",
    "crates/modules/rustok-taxonomy/src/owner_category_sync.rs",
    "crates/ui/fly/src/rich_text.rs",
    "crates/utils/rustok-doctor/tests/logic.rs",
    "crates/workers/rustok-sandbox/src/capability/data.rs",
];

// D05.2 is not part of the D04 producer-selection rehearsal. Compare
// public finding keys and preview witnesses without feeding either into
// the D04 approval set or making line agreement a semantic verdict.
#[cfg(test)]
const ORDERED_STATE_EFFECT_RULES: &[&str] = &[
    crate::catalog::rule::RUST_EVENT_BEFORE_MUTATION.id(),
    crate::catalog::rule::RUST_REPEATED_EVENT_PUBLICATION.id(),
    crate::catalog::rule::RUST_CACHE_INVALIDATION_BEFORE_MUTATION.id(),
];

#[cfg(test)]
const CACHED_PREDECESSOR_RULES: &[&str] =
    &[crate::catalog::rule::RUST_CACHED_PRE_MUTATION_RETURNED.id()];

#[cfg(test)]
const STATE_EFFECT_CORPUS: &[&str] = &[
    "apps/server/src/middleware/locale.rs",
    "apps/server/src/services/build_event_hub.rs",
    "apps/server/src/services/field_definition_cache_base.rs",
    "apps/server/src/services/rbac_committed_mutations.rs",
    "crates/libs/rustok-core/src/cache_atomic.rs",
    "crates/libs/rustok-outbox-storage/src/transactional.rs",
    "crates/modules/rustok-cache/src/backend_generation.rs",
    "crates/modules/rustok-events-module/src/event_dlq_duplicate_alert_observer.rs",
    "crates/modules/rustok-outbox/tests/transactional_events_test.rs",
];

#[cfg(test)]
#[derive(Debug, Default)]
struct StateEffectReport {
    shared: BTreeSet<Key>,
    legacy_only: BTreeSet<Key>,
    unassessed_legacy: BTreeSet<Key>,
    preview_only: BTreeSet<Key>,
    excluded: BTreeSet<Key>,
    conditional: BTreeSet<Key>,
    legacy_multiple: BTreeMap<Key, usize>,
    preview_multiple: BTreeMap<Key, usize>,
    witnesses: Vec<Witness>,
    incomplete: bool,
    invalid_evidence: bool,
}

#[cfg(test)]
fn compare_state_effect_group(
    original: &str,
    rules: &[&str],
    findings: &[Finding],
    (mut witnesses, incomplete): (Vec<Witness>, bool),
) -> StateEffectReport {
    let starts: Vec<_> = std::iter::once(0)
        .chain(original.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect();
    let mut report = StateEffectReport {
        incomplete,
        ..StateEffectReport::default()
    };
    let mut legacy_counts = BTreeMap::<Key, usize>::new();
    for finding in findings
        .iter()
        .filter(|finding| rules.contains(&finding.pattern_id))
    {
        *legacy_counts
            .entry((finding.pattern_id, finding.line))
            .or_default() += 1;
    }
    let mut preview_counts = BTreeMap::<Key, usize>::new();
    ordered_witnesses(&mut witnesses);
    for witness in &witnesses {
        if !rules.contains(&witness.key.0) || !witness.has_valid_source(original, &starts) {
            report.invalid_evidence = true;
            report.incomplete = true;
            continue;
        }
        if witness.excluded {
            report.excluded.insert(witness.key);
            continue;
        }
        if witness.conditional {
            report.conditional.insert(witness.key);
        }
        *preview_counts.entry(witness.key).or_default() += 1;
    }
    let legacy: BTreeSet<_> = legacy_counts.keys().copied().collect();
    let preview: BTreeSet<_> = preview_counts.keys().copied().collect();
    report.shared.extend(legacy.intersection(&preview).copied());
    report
        .preview_only
        .extend(preview.difference(&legacy).copied());
    let missing = legacy.difference(&preview).copied();
    if report.incomplete {
        report.unassessed_legacy.extend(missing);
    } else {
        report.legacy_only.extend(missing);
    }
    legacy_counts.retain(|_, count| *count > 1);
    preview_counts.retain(|_, count| *count > 1);
    report.legacy_multiple = legacy_counts;
    report.preview_multiple = preview_counts;
    report.witnesses = witnesses;
    report
}

#[cfg(test)]
fn write_state_effect_comparison(
    label: &str,
    relative: &str,
    original: &str,
    mut output: impl std::io::Write,
) -> std::io::Result<()> {
    let (observed, legacy) = Observed::scan_with_findings(Path::new(relative), original);
    for (group, rules, preview) in [
        (
            "ordered event/cache",
            ORDERED_STATE_EFFECT_RULES,
            validation_preview::observe_ordered_state_effects(original, &observed),
        ),
        (
            "cached predecessor",
            CACHED_PREDECESSOR_RULES,
            validation_preview::observe_cached_predecessor(original, &observed),
        ),
    ] {
        let comparison = compare_state_effect_group(original, rules, &legacy, preview);
        assert!(
            !comparison.invalid_evidence,
            "{relative} ({group}): {comparison:#?}"
        );
        writeln!(
            output,
            "D05.2 {label}{relative} ({group}), parse_failed={}: {comparison:?}",
            observed.parse_failed,
        )?;
    }
    Ok(())
}

#[cfg(test)]
fn compare_state_effect_corpus(
    workspace: &Path,
    mut output: impl std::io::Write,
) -> std::io::Result<()> {
    for relative in STATE_EFFECT_CORPUS {
        let path = workspace.join(relative);
        assert!(
            std::fs::metadata(&path)?.len() <= 500_000,
            "oversized corpus file: {relative}"
        );
        let original = std::fs::read_to_string(path)?;
        assert!(
            original.len() <= 500_000,
            "oversized corpus file: {relative}"
        );
        write_state_effect_comparison("", relative, &original, &mut output)?;
    }
    writeln!(
        output,
        "D05.2: line-key observations only; no producer or parity approval."
    )
}

// Inventory only mainline source paths. Inline test scopes may still
// shortlist a file; eligibility in the real analyzers controls findings.
#[cfg(test)]
fn state_effect_production_path(path: &str) -> bool {
    (path.starts_with("crates/") || path.starts_with("apps/"))
        && path.contains("/src/")
        && !path.starts_with("crates/utils/rustok-doctor/")
        && path.ends_with(".rs")
        && !path.ends_with("/tests.rs")
        && !path.ends_with("_test.rs")
        && !path.ends_with("_tests.rs")
        && !path.split('/').any(|part| {
            matches!(
                part,
                "tests"
                    | "benches"
                    | "fixtures"
                    | "mocks"
                    | "testing"
                    | "test_helpers"
                    | "test_support"
            )
        })
}

#[cfg(test)]
fn state_effect_source_text_hint(original: &str) -> bool {
    // All current admitted local source names contain one of these
    // substrings. This is a cheap hint, never a matching rule.
    original.contains('?')
        && ["cache", "event", "publish"]
            .iter()
            .any(|name| original.contains(name))
}

#[cfg(test)]
#[derive(Default)]
struct StateEffectShapes {
    source: bool,
    operations: usize,
}

#[cfg(test)]
impl<'ast> syn::visit::Visit<'ast> for StateEffectShapes {
    fn visit_expr(&mut self, expr: &'ast syn::Expr) {
        use super::ast;

        if self.shortlisted() {
            return;
        }
        if matches!(expr, syn::Expr::Try(_)) {
            self.source |= ast::is_state_effect_source(expr);
            if ast::select_ordered_state_effect(expr).is_some()
                || ast::select_cached_predecessor_effect(expr).is_some()
            {
                self.operations += 1;
            }
        }
        // This is a file shortlist, not a proof of same-root or runtime
        // order. Once both hints are present no more syntax is needed.
        if !self.shortlisted() {
            syn::visit::visit_expr(self, expr);
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if !crate::syntax::is_test_item(&module.attrs) {
            syn::visit::visit_item_mod(self, module);
        }
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if !crate::syntax::is_test_item(&function.attrs) {
            syn::visit::visit_item_fn(self, function);
        }
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        if !crate::syntax::is_test_item(&function.attrs) {
            syn::visit::visit_impl_item_fn(self, function);
        }
    }
}

#[cfg(test)]
impl StateEffectShapes {
    fn shortlisted(&self) -> bool {
        self.source && self.operations >= 2
    }
}

#[cfg(test)]
#[derive(Debug, Default)]
struct StateEffectDiscovery {
    eligible: usize,
    oversized: usize,
    non_regular: usize,
    text_candidates: usize,
    parse_failed: usize,
    source_shape: usize,
    shortlisted: usize,
    fixed_corpus: usize,
    compared: usize,
    deferred: usize,
}

#[cfg(test)]
fn discover_state_effect_witnesses(
    workspace: &Path,
    mut output: impl std::io::Write,
) -> std::io::Result<()> {
    use syn::visit::Visit;

    const MAX_FILE_BYTES: u64 = 500_000;
    const MAX_EXTRA_COMPARISONS: usize = 64;
    let tracked = std::process::Command::new("git")
        .current_dir(workspace)
        .args(["ls-files", "-z", "--", "crates", "apps"])
        .output()?;
    if !tracked.status.success() {
        return Err(std::io::Error::other(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&tracked.stderr),
        )));
    }
    let raw = std::str::from_utf8(&tracked.stdout).map_err(std::io::Error::other)?;
    let paths: BTreeSet<_> = raw
        .split('\0')
        .filter(|path| state_effect_production_path(path))
        .collect();
    let mut stats = StateEffectDiscovery::default();
    for relative in paths {
        stats.eligible += 1;
        let path = workspace.join(relative);
        let metadata = std::fs::symlink_metadata(&path)?;
        if !metadata.is_file() {
            stats.non_regular += 1;
            continue;
        }
        if metadata.len() > MAX_FILE_BYTES {
            stats.oversized += 1;
            writeln!(output, "D05.2 discovery skipped oversized file: {relative}")?;
            continue;
        }
        let original = std::fs::read_to_string(path)?;
        if original.len() as u64 > MAX_FILE_BYTES {
            stats.oversized += 1;
            writeln!(
                output,
                "D05.2 discovery skipped oversized file after read: {relative}"
            )?;
            continue;
        }
        if !state_effect_source_text_hint(&original) {
            continue;
        }
        stats.text_candidates += 1;
        let Ok(file) = syn::parse_file(&original) else {
            stats.parse_failed += 1;
            writeln!(output, "D05.2 discovery could not parse: {relative}")?;
            continue;
        };
        let mut shapes = StateEffectShapes::default();
        shapes.visit_file(&file);
        if shapes.source {
            stats.source_shape += 1;
        }
        if !shapes.shortlisted() {
            if shapes.source {
                writeln!(
                    output,
                    "D05.2 discovery source shape without second operation: {relative}"
                )?;
            }
            continue;
        }
        stats.shortlisted += 1;
        if STATE_EFFECT_CORPUS.contains(&relative) {
            stats.fixed_corpus += 1;
        } else if stats.compared >= MAX_EXTRA_COMPARISONS {
            stats.deferred += 1;
            writeln!(
                output,
                "D05.2 discovery deferred by comparison limit: {relative}"
            )?;
        } else {
            write_state_effect_comparison("discovery ", relative, &original, &mut output)?;
            stats.compared += 1;
        }
    }
    assert!(stats.eligible > 0, "empty D05.2 production discovery scope");
    writeln!(
        output,
        "D05.2 discovery summary (shape shortlist, not a verdict): {stats:?}"
    )
}

// Keep documented owner behavior as live negative controls, using the
// actual methods in the checkout rather than edited copies made to fit
// Doctor's syntax. Delimit each assertion by the method's source span.
#[test]
fn state_effect_owner_controls_do_not_report_documented_operations() {
    use crate::dataflow::SourceMap;
    use syn::spanned::Spanned;

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for (relative, owner, method, contract) in [
        (
            "apps/server/src/services/build_event_hub.rs",
            "BuildEventHub",
            "publish",
            "process-local broadcast, not an owner transaction",
        ),
        (
            "apps/server/src/services/build_event_hub.rs",
            "CompositeBuildEventPublisher",
            "publish",
            "intentional fan-out to configured publisher adapters",
        ),
        (
            "crates/libs/rustok-outbox-storage/src/transactional.rs",
            "OutboxEventWriter",
            "publish_root_envelope_in_tx",
            "owner transaction stages an envelope, with delivery after commit",
        ),
        (
            "crates/libs/rustok-core/src/cache_atomic.rs",
            "InMemoryCacheBackend",
            "invalidate",
            "serialized local cache invalidation, not an owner state write",
        ),
        (
            "crates/modules/rustok-cache/src/backend_generation.rs",
            "GenerationAwareCacheBackend",
            "invalidate",
            "bounded retry observes a new physical namespace before retrying",
        ),
        (
            "apps/server/src/middleware/locale.rs",
            "TenantLocaleCache",
            "get_or_load_with",
            "post-await generation and listener checks fence loaded snapshots",
        ),
    ] {
        let path = Path::new(relative);
        let source =
            std::fs::read_to_string(workspace.join(path)).expect("owner control must be readable");
        let file = syn::parse_file(&source).expect("owner control must parse");
        let mut methods = file
            .items
            .iter()
            .filter_map(|item| {
                let syn::Item::Impl(item) = item else {
                    return None;
                };
                let syn::Type::Path(ty) = item.self_ty.as_ref() else {
                    return None;
                };
                ty.path
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == owner)
                    .then_some(item)
            })
            .flat_map(|item| &item.items)
            .filter_map(|item| {
                let syn::ImplItem::Fn(function) = item else {
                    return None;
                };
                (function.sig.ident == method).then_some(function)
            });
        let function = methods
            .next()
            .unwrap_or_else(|| panic!("missing owner control: {owner}::{method}"));
        assert!(
            methods.next().is_none(),
            "ambiguous owner control: {owner}::{method}"
        );
        let span = SourceMap::new(&source, &file)
            .and_then(|map| map.range(function.span()))
            .expect("owner control needs original source provenance");
        let starts: Vec<_> = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        let lines = starts.partition_point(|start| *start <= span.start)
            ..=starts.partition_point(|start| *start < span.end);

        let (observed, legacy) = Observed::scan_with_findings(path, &source);
        assert!(!observed.parse_failed, "{relative} ({contract})");
        for (rules, preview) in [
            (
                ORDERED_STATE_EFFECT_RULES,
                validation_preview::observe_ordered_state_effects(&source, &observed),
            ),
            (
                CACHED_PREDECESSOR_RULES,
                validation_preview::observe_cached_predecessor(&source, &observed),
            ),
        ] {
            let report = compare_state_effect_group(&source, rules, &legacy, preview);
            assert!(!report.invalid_evidence, "{owner}::{method}: {report:?}");
            assert!(
                !legacy
                    .iter()
                    .any(|finding| rules.contains(&finding.pattern_id)
                        && lines.contains(&finding.line)),
                "legacy finding in {owner}::{method}: {contract}; {report:?}",
            );
            assert!(
                !report
                    .witnesses
                    .iter()
                    .any(|witness| !witness.excluded && span.contains(&witness.anchor)),
                "preview finding in {owner}::{method}: {contract}; {report:?}",
            );
        }
    }
}

#[test]
fn state_effect_discovery_requires_a_real_source_shape_and_two_operations() {
    use syn::visit::Visit;

    for (original, source, shortlisted) in [
        (
            "fn f() { /* cache.invalidate(key)?; */ repo.update(key)?; repo.save(key)?; }",
            false,
            false,
        ),
        (
            "#[cfg(test)] mod tests { fn f() { cache.invalidate(key)?; repo.update(key)?; } }",
            false,
            false,
        ),
        ("fn f() { let old = cache.get(key)?; }", true, false),
        ("fn f() { cache.remove(key)?; }", true, false),
        (
            "fn f() { publisher.emit(key).await?; let z = 1; repo.update(key).await?; }",
            true,
            true,
        ),
        (
            "fn f() { let old = cache.lookup(key)?; repo.update(key)?; Ok(old) }",
            true,
            true,
        ),
    ] {
        assert!(state_effect_source_text_hint(original));
        let file = syn::parse_file(original).expect("discovery fixture");
        let mut shapes = StateEffectShapes::default();
        shapes.visit_file(&file);
        assert_eq!(shapes.source, source, "{original}");
        assert_eq!(shapes.shortlisted(), shortlisted, "{original}");
    }
    assert!(state_effect_production_path(
        "crates/libs/cache/src/store.rs"
    ));
    assert!(!state_effect_production_path(
        "crates/libs/cache/src/store_test.rs"
    ));
    assert!(!state_effect_production_path(
        "crates/libs/cache/src/tests.rs"
    ));
    assert!(!state_effect_production_path(
        "crates/libs/cache/tests/store.rs"
    ));
    assert!(!state_effect_production_path(
        "crates/utils/rustok-doctor/src/hygiene/validation_preview.rs"
    ));
}

#[test]
fn state_effect_comparison_keeps_public_positives_and_separated_preview_deltas() {
    use crate::catalog::rule::{
        RUST_CACHE_INVALIDATION_BEFORE_MUTATION, RUST_EVENT_BEFORE_MUTATION,
    };

    let source = r#"fn publish(events: Events, repo: Repo, key: Key) -> Result<(), E> {
    events.publish(key)?;
    repo.update(key)?;
    Ok(())
}
fn invalidate(cache: Cache, repo: Repo, key: Key) -> Result<(), E> {
    cache.invalidate(key)?;
    let gap = 1;
    repo.update(key)?;
    Ok(())
}"#;
    let (observed, legacy) = Observed::scan_with_findings(Path::new("src/service.rs"), source);
    let report = compare_state_effect_group(
        source,
        ORDERED_STATE_EFFECT_RULES,
        &legacy,
        validation_preview::observe_ordered_state_effects(source, &observed),
    );
    let shared = (RUST_EVENT_BEFORE_MUTATION.id(), 3);
    let added = (RUST_CACHE_INVALIDATION_BEFORE_MUTATION.id(), 9);
    assert!(!report.invalid_evidence, "{report:?}");
    assert_eq!(report.shared, BTreeSet::from([shared]));
    assert_eq!(report.preview_only, BTreeSet::from([added]));

    let (observed, legacy) = Observed::scan_with_findings(Path::new("tests/service.rs"), source);
    let report = compare_state_effect_group(
        source,
        ORDERED_STATE_EFFECT_RULES,
        &legacy,
        validation_preview::observe_ordered_state_effects(source, &observed),
    );
    assert!(!report.invalid_evidence, "{report:?}");
    assert!(
        report.shared.is_empty() && report.preview_only.is_empty(),
        "{report:?}"
    );
    assert_eq!(report.excluded, BTreeSet::from([shared, added]));
}

#[test]
fn state_effect_comparison_retains_conditional_same_line_occurrences() {
    use crate::catalog::rule::RUST_REPEATED_EVENT_PUBLICATION;

    let source = r#"#[cfg(feature = "events")]
fn f(events: Events, key: Key) -> Result<(), E> {
    events.publish(key)?; events.publish(key)?; events.publish(key)?;
    Ok(())
}"#;
    let (observed, legacy) = Observed::scan_with_findings(Path::new("src/service.rs"), source);
    let report = compare_state_effect_group(
        source,
        ORDERED_STATE_EFFECT_RULES,
        &legacy,
        validation_preview::observe_ordered_state_effects(source, &observed),
    );
    let key = (RUST_REPEATED_EVENT_PUBLICATION.id(), 3);
    assert!(!report.invalid_evidence, "{report:?}");
    assert_eq!(report.conditional, BTreeSet::from([key]));
    assert_eq!(report.preview_multiple, BTreeMap::from([(key, 2)]));
    assert_ne!(report.witnesses[0].anchor, report.witnesses[1].anchor);
}

#[test]
fn state_effect_comparison_does_not_count_missing_incomplete_or_invalid_witnesses_as_removals() {
    use crate::catalog::rule::RUST_EVENT_BEFORE_MUTATION;

    let source = "fn f(events: Events, repo: Repo, key: Key) -> Result<(), E> {\n    events.publish(key)?;\n    repo.update(key)?;\n    Ok(())\n}";
    let (_, legacy) = Observed::scan_with_findings(Path::new("src/service.rs"), source);
    let key = (RUST_EVENT_BEFORE_MUTATION.id(), 3);
    let complete = compare_state_effect_group(
        source,
        ORDERED_STATE_EFFECT_RULES,
        &legacy,
        (Vec::new(), false),
    );
    assert_eq!(complete.legacy_only, BTreeSet::from([key]));
    let incomplete = compare_state_effect_group(
        source,
        ORDERED_STATE_EFFECT_RULES,
        &legacy,
        (Vec::new(), true),
    );
    assert!(incomplete.legacy_only.is_empty());
    assert_eq!(incomplete.unassessed_legacy, BTreeSet::from([key]));

    let invalid = Witness {
        key,
        source: 0..0,
        sink: 0..1,
        excluded: false,
        anchor: 0,
        conditional: false,
        guard_uncertain: None,
    };
    let rejected = compare_state_effect_group(
        source,
        ORDERED_STATE_EFFECT_RULES,
        &legacy,
        (vec![invalid], false),
    );
    assert!(rejected.invalid_evidence && rejected.incomplete);
    assert!(rejected.shared.is_empty() && rejected.legacy_only.is_empty());
    assert_eq!(rejected.unassessed_legacy, BTreeSet::from([key]));
}

// Corpus-wide readiness is distinct from per-file rehearsal. A ready row
// still requires manual review, scoped verification and explicit approval.
#[cfg(test)]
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
    legacy_multiple: usize,
    multiple_sql_origins: usize,
    uncertain_guards: usize,
    anchor_deltas: usize,
    endpoint_deltas: usize,
    record_handoff_deltas: usize,
    incomplete_files: usize,
    incomplete_stages: BTreeMap<&'static str, usize>,
    sql_incomplete_lines: BTreeSet<usize>,
}

#[cfg(test)]
impl CorpusRow {
    fn observe(&mut self, rule: &'static str, report: &Report, control: bool) {
        let count = |keys: &BTreeSet<Key>| keys.iter().filter(|(id, _)| *id == rule).count();
        let shared = count(&report.shared);
        self.shared += shared;
        if !control {
            self.non_control_shared += shared;
        }
        self.legacy_only += count(&report.legacy_only);
        self.unassessed += count(&report.unassessed_legacy);
        self.preview_only += count(&report.preview_only);
        self.excluded += count(&report.excluded);
        let sql = rule == RAW_SQL_INTERP.id();
        self.conditional += if sql {
            report.conditional_sql.len()
        } else {
            count(&report.conditional_validation)
        };
        self.multiple += report
            .multiple_evidence
            .iter()
            .filter(|((id, _), _)| *id == rule)
            .count();
        self.legacy_multiple += report
            .legacy_multiple
            .keys()
            .filter(|(id, _)| *id == rule)
            .count();
        self.multiple_sql_origins += count(&report.multiple_sql_origins);
        self.uncertain_guards += count(&report.uncertain_guards);
        self.anchor_deltas += report
            .anchor_deltas
            .keys()
            .filter(|(id, _)| *id == rule)
            .count();
        self.endpoint_deltas += report
            .endpoint_deltas
            .keys()
            .filter(|(id, _)| *id == rule)
            .count();
        if sql {
            self.sql_incomplete_lines
                .extend(report.sql_incomplete_lines.iter().copied());
        }
        let stages = if sql {
            &report.sql_incomplete_stages
        } else {
            &report.validation_incomplete_stages
        };
        for stage in stages {
            *self.incomplete_stages.entry(*stage).or_default() += 1;
        }
        self.incomplete_files += usize::from(
            report.parse_failed
                || if sql {
                    report.sql_incomplete
                } else {
                    report.validation_incomplete
                },
        );
    }

    fn blockers(&self) -> Vec<&'static str> {
        let mut blockers = Vec::new();
        if self.non_control_shared == 0 {
            blockers.push("no non-control shared positive");
        }
        if self.legacy_only != 0 {
            blockers.push("legacy-only keys");
        }
        if self.unassessed != 0 {
            blockers.push("unassessed legacy keys");
        }
        if self.preview_only != 0 {
            blockers.push("preview-only keys");
        }
        if self.conditional != 0 {
            blockers.push("conditional evidence");
        }
        if self.multiple != 0 {
            blockers.push("multiple witnesses");
        }
        if self.legacy_multiple != 0 {
            blockers.push("multiple legacy findings");
        }
        if self.multiple_sql_origins != 0 {
            blockers.push("multiple SQL origins");
        }
        if self.uncertain_guards != 0 {
            blockers.push("uncertain guard evidence");
        }
        if self.anchor_deltas != 0 {
            blockers.push("different or unavailable primary anchors");
        }
        if self.endpoint_deltas != 0 {
            blockers.push("different or unavailable source/sink endpoints");
        }
        if self.record_handoff_deltas != 0 {
            blockers.push("full-record handoff rejected");
        }
        if self.incomplete_files != 0 {
            blockers.push("incomplete files");
        }
        blockers
    }
}

#[test]
#[ignore = "explicit repository corpus review; inspect every reported delta"]
fn compare_selected_repository_corpus() -> std::io::Result<()> {
    use std::io::Write;

    let mut report_output = std::io::stdout().lock();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut totals = BTreeMap::new();
    for rule in std::iter::once(RAW_SQL_INTERP.id()).chain(validation_preview::RULES) {
        totals.insert(rule, CorpusRow::default());
    }
    let approved: BTreeSet<_> = std::iter::once(RAW_SQL_INTERP.id())
        .chain(validation_preview::RULES)
        .collect();
    for relative in CORPUS {
        let path = workspace.join(relative);
        let size = std::fs::metadata(&path)
            .expect("selected corpus file")
            .len();
        assert!(size <= 500_000, "oversized corpus file: {relative}");
        let original = std::fs::read_to_string(&path).expect("selected UTF-8 corpus file");
        assert!(
            original.len() <= 500_000,
            "oversized corpus file: {relative}"
        );
        let relative_path = Path::new(relative);
        let (observed, legacy) = Observed::scan_with_findings(relative_path, &original);
        let report = compare_observed(&original, &observed);
        assert!(!report.invalid_comparison, "{relative}: {report:#?}");
        let (key_owners, _) = report.rehearsal(&approved);
        let (record_owners, selected) =
            rehearse_records(relative_path, &original, &report, &legacy, &approved);
        assert_eq!(
            selected, legacy,
            "{relative}: rehearsal changed public findings"
        );
        assert_eq!(
            report.sql_incomplete,
            !report.sql_incomplete_stages.is_empty(),
            "{relative}"
        );
        assert_eq!(
            report.validation_incomplete,
            !report.validation_incomplete_stages.is_empty(),
            "{relative}"
        );
        writeln!(
            report_output,
            "{relative}: {report:#?}; key owners={key_owners:?}; full-record owners={record_owners:?}"
        )?;
        // Explicit test-path control cannot establish non-control coverage.
        // Non-control matches are still candidates, not verified defects.
        let control = relative.starts_with("crates/utils/rustok-doctor/tests/");
        for (&rule, row) in &mut totals {
            row.observe(rule, &report, control);
            // An otherwise eligible key handoff is not full-record parity.
            if key_owners[rule] == Producer::Preview && record_owners[rule] == Producer::Legacy {
                row.record_handoff_deltas += 1;
            }
        }
    }
    for (rule, row) in totals {
        let blockers = row.blockers();
        let status = if blockers.is_empty() {
            "ready for review"
        } else {
            "blocked"
        };
        writeln!(
            report_output,
            "{rule}: {row:?}; {status}; blockers={blockers:?}"
        )?;
    }
    writeln!(
        report_output,
        "Observation only: no production approval; review every per-file witness and exclusion."
    )?;
    compare_state_effect_corpus(&workspace, &mut report_output)?;
    discover_state_effect_witnesses(&workspace, &mut report_output)?;
    report_output.flush()
}

#[test]
fn production_propagated_validation_controls_do_not_report_lost_results() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for (relative, call) in [
        (
            "crates/ui/fly/src/rich_text.rs",
            "validate_node(document, 0, &mut nodes)?;",
        ),
        (
            "crates/workers/rustok-sandbox/src/capability/data.rs",
            "self.validate_write(call, input)?;",
        ),
    ] {
        let path = Path::new(relative);
        let source = std::fs::read_to_string(workspace.join(path))
            .expect("production negative control must be readable");
        let lines: Vec<_> = source.lines().collect();
        let mut matches = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim() == call);
        let (index, _) = matches.next().expect("original propagated validation");
        assert!(matches.next().is_none(), "{relative}: ambiguous control");
        assert_eq!(lines.get(index + 1).map(|line| line.trim()), Some("Ok(())"));
        let report = compare(path, &source);
        assert!(!report.parse_failed, "{relative}: {report:#?}");
        assert!(!report.validation_incomplete, "{relative}: {report:#?}");
        for rule in [
            "P-RUST-IGNORED-VALIDATION-RESULT",
            "P-RUST-VALIDATION-BEFORE-SUCCESS",
        ] {
            for line in [index + 1, index + 2] {
                let key = (rule, line);
                assert!(
                    !report.shared.contains(&key)
                        && !report.legacy_only.contains(&key)
                        && !report.unassessed_legacy.contains(&key)
                        && !report.preview_only.contains(&key)
                        && report.witnesses.iter().all(|witness| witness.key != key),
                    "{relative}: propagated result reported as lost: {report:#?}"
                );
            }
        }
    }
}

// Discover candidate files with the actual legacy producer, not source-text
// approximations. The explicit scope avoids Commerce owners and Doctor's
// synthetic examples. This is a search aid, not an acceptance corpus.
#[test]
#[ignore = "explicit production witness discovery; review candidates before adding to the fixed corpus"]
fn discover_repository_corpus_candidates() -> std::io::Result<()> {
    use std::io::Write;

    let mut report_output = std::io::stdout().lock();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let output = std::process::Command::new("git")
        .current_dir(&workspace)
        .args([
            "ls-files",
            "-z",
            "--",
            "crates/libs",
            "crates/utils",
            "crates/workers",
            "crates/ui",
            "apps/server/src",
            "crates/modules/alloy",
            "crates/modules/flex",
            "crates/modules/rustok-auth",
            "crates/modules/rustok-blog",
            "crates/modules/rustok-comments",
            "crates/modules/rustok-content",
            "crates/modules/rustok-content-orchestration",
            "crates/modules/rustok-forum",
            "crates/modules/rustok-mcp",
            "crates/modules/rustok-media",
            "crates/modules/rustok-messenger",
            "crates/modules/rustok-modules",
            "crates/modules/rustok-page-builder",
            "crates/modules/rustok-pages",
            "crates/modules/rustok-rbac",
            "crates/modules/rustok-security",
            "crates/modules/rustok-tenant",
            "crates/modules/rustok-translation",
            "crates/modules/rustok-workflow",
            "crates/modules/rustok-ai",
            "crates/modules/rustok-cache",
            "crates/modules/rustok-calendar",
            "crates/modules/rustok-calls",
            "crates/modules/rustok-channel",
            "crates/modules/rustok-distribution",
            "crates/modules/rustok-docs",
            "crates/modules/rustok-email",
            "crates/modules/rustok-events-module",
            "crates/modules/rustok-forms",
            "crates/modules/rustok-groups",
            "crates/modules/rustok-iggy",
            "crates/modules/rustok-iggy-connector",
            "crates/modules/rustok-index",
            "crates/modules/rustok-moderation",
            "crates/modules/rustok-navigation",
            "crates/modules/rustok-newsletter",
            "crates/modules/rustok-notifications",
            "crates/modules/rustok-outbox",
            "crates/modules/rustok-profiles",
            "crates/modules/rustok-reactions",
            "crates/modules/rustok-region",
            "crates/modules/rustok-search",
            "crates/modules/rustok-seo",
            "crates/modules/rustok-social-graph",
            "crates/modules/rustok-tasks",
            "crates/modules/rustok-taxonomy",
            "apps/admin",
            "apps/storefront",
            "apps/dioxus-admin",
        ])
        .output()
        .expect("Git checkout required for candidate discovery");
    assert!(
        output.status.success(),
        "git ls-files failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let paths = String::from_utf8(output.stdout).expect("UTF-8 repository paths");
    let mut totals: BTreeMap<_, usize> = std::iter::once(RAW_SQL_INTERP.id())
        .chain(validation_preview::RULES)
        .map(|rule| (rule, 0))
        .collect();
    let mut scanned = 0;
    let mut parse_failures = 0;
    let mut oversized = 0;
    for relative in paths
        .split('\0')
        .filter(|path| path.ends_with(".rs") && path.contains("/src/"))
    {
        // Exclude obvious non-production paths; the analyzer also applies
        // its canonical source eligibility rules. Review each remaining hit.
        if relative.starts_with("crates/utils/rustok-doctor/")
            || relative.split('/').any(|part| {
                matches!(
                    part,
                    "tests"
                        | "benches"
                        | "fixtures"
                        | "mocks"
                        | "testing"
                        | "test_helpers"
                        | "test_support"
                )
            })
            || relative.ends_with("_test.rs")
            || relative.ends_with("_tests.rs")
        {
            continue;
        }
        let path = workspace.join(relative);
        if std::fs::metadata(&path)
            .expect("tracked source metadata")
            .len()
            > 500_000
        {
            oversized += 1;
            writeln!(report_output, "oversized source: {relative}")?;
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("tracked UTF-8 source");
        assert!(
            source.len() <= 500_000,
            "oversized source after read: {relative}"
        );
        scanned += 1;
        let observed = Observed::scan(Path::new(relative), &source);
        if observed.parse_failed {
            parse_failures += 1;
            writeln!(report_output, "parse failure: {relative}")?;
        }
        if observed.legacy.is_empty() {
            continue;
        }
        for (rule, _) in &observed.legacy {
            *totals.get_mut(rule).expect("D04 rule") += 1;
        }
        let report = compare_observed(&source, &observed);
        assert!(!report.invalid_comparison, "{relative}: {report:#?}");
        writeln!(report_output, "candidate {relative}: {report:#?}")?;
    }
    assert!(scanned > 0, "empty discovery scope");
    writeln!(
        report_output,
        "Discovery only: scanned={scanned}, parse_failures={parse_failures}, oversized={oversized}"
    )?;
    writeln!(
        report_output,
        "Legacy candidate rule/line counts: {totals:?}; no production approval"
    )?;
    report_output.flush()
}

#[test]
fn alternate_anchor_hints_do_not_merge_or_hide_semantic_deltas() {
    let source = "guard();\noperation();\nother();\n";
    let key = ("P-RUST-STALE-VALIDATION", 2);
    let old = ("P-RUST-STALE-VALIDATION", 1);
    let missing = BTreeSet::from([old, ("P-RUST-STALE-VALIDATION", 3)]);
    let added = BTreeSet::from([key]);
    let witnesses = [Witness {
        key,
        source: 0..7,
        sink: 9..20,
        excluded: false,
        anchor: 9,
        conditional: false,
        guard_uncertain: None,
    }];
    assert_eq!(
        alternate_anchors(source, &witnesses, &missing, &added),
        BTreeSet::from([(old, key)])
    );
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
    assert!(
        report
            .witnesses
            .iter()
            .any(|witness| witness.key.0 == RAW_SQL_INTERP.id()
                && source[witness.source.clone()].contains("format!")
                && &source[witness.sink.clone()] == "execute_unprepared")
    );
    assert!(
        report
            .witnesses
            .iter()
            .any(|witness| witness.key.0 == "P-CHECK-THEN-UNWRAP"
                && &source[witness.source.clone()] == "value.is_some()"
                && &source[witness.sink.clone()] == "unwrap")
    );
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
    assert!(
        report
            .legacy_only
            .iter()
            .all(|(rule, _)| *rule != RAW_SQL_INTERP.id())
    );
    assert!(
        report
            .witnesses
            .iter()
            .any(|witness| witness.key.0 == RAW_SQL_INTERP.id()
                && source[witness.source.clone()].contains("SELECT"))
    );
}

#[test]
fn conditional_validation_is_not_conflated_with_scope_exclusion() {
    let source = r#"#[cfg(feature = "extra")]
fn f(input: Input) { validate(input); }
fn g(input: Input) { validate(input); }"#;
    let key = ("P-RUST-IGNORED-VALIDATION-RESULT", 2);
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.conditional_validation.contains(&key));
    assert!(
        !report
            .conditional_validation
            .contains(&("P-RUST-IGNORED-VALIDATION-RESULT", 3))
    );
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
    let approved = std::iter::once(RAW_SQL_INTERP.id())
        .chain(validation_preview::RULES)
        .collect();
    let (owners, keys) = report.rehearsal(&approved);
    assert!(owners.values().all(|owner| *owner == Producer::Legacy));
    assert_eq!(keys, Observed::scan(path, source).legacy);
}

#[test]
fn every_migrated_rule_retains_a_known_legacy_positive() {
    let cases = [
        (
            RAW_SQL_INTERP.id(),
            2,
            r#"fn f(db: Db, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
}"#,
        ),
        (
            "P-CHECK-THEN-UNWRAP",
            2,
            r#"fn f(value: Option<u8>) {
    if value.is_some() { value.unwrap(); }
}"#,
        ),
        (
            "P-RUST-INVERTED-RESULT-GUARD",
            2,
            r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Ok(()); }
    Err(error)
}"#,
        ),
        (
            "P-RUST-IGNORED-VALIDATION-RESULT",
            2,
            r#"fn f(input: Input) {
    validate(input);
}"#,
        ),
        (
            "P-RUST-VALIDATION-BEFORE-SUCCESS",
            3,
            r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    Ok(())
}"#,
        ),
        (
            "P-RUST-GUARD-TARGET-MISMATCH",
            3,
            r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    save(target)?;
    Ok(())
}"#,
        ),
        (
            "P-RUST-MUTATION-BEFORE-VALIDATION",
            3,
            r#"fn f(input: Input) -> Result<(), E> {
    save(input)?;
    if !validate(input) { return Err(error); }
    Ok(())
}"#,
        ),
        (
            "P-RUST-VALIDATION-RESULT-REPLACED",
            3,
            r#"fn f(input: Input) {
    let mut decision = validate(input);
    decision = true;
}"#,
        ),
        (
            "P-RUST-STALE-VALIDATION",
            5,
            r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    let decision = validate(input);
    input = other;
    if !decision { return Err(error); }
    save(input)?;
    Ok(())
}"#,
        ),
    ];
    let mut covered = BTreeSet::new();
    let path = Path::new("src/service.rs");
    for (rule, line, source) in cases {
        assert!(covered.insert(rule), "duplicate fixture rule: {rule}");
        let report = compare(path, source);
        let key = (rule, line);
        assert!(report.shared.contains(&key), "{rule}: {report:?}");
        assert!(
            report.witnesses.iter().any(|witness| witness.key == key
                && !witness.excluded
                && source
                    .get(witness.source.clone())
                    .is_some_and(|value| !value.is_empty())
                && source
                    .get(witness.sink.clone())
                    .is_some_and(|value| !value.is_empty())),
            "{rule}: missing original evidence"
        );
        let findings = super::scan_source(path, source);
        let projected = if rule == RAW_SQL_INTERP.id() {
            flow_preview::project_findings(path, source, &report.witnesses)
        } else {
            validation_preview::project_findings(path, source, rule, &report.witnesses)
        }
        .unwrap_or_else(|| panic!("{rule}: cannot project known positive: {report:?}"));
        assert_eq!(
            projected.iter().find(|f| f.line == line),
            findings
                .iter()
                .find(|f| f.pattern_id == rule && f.line == line),
            "{rule}: independent public metadata differs"
        );
        assert_eq!(
            report,
            compare(path, source),
            "{rule}: nondeterministic report"
        );
    }
    assert_eq!(
        covered,
        std::iter::once(RAW_SQL_INTERP.id())
            .chain(validation_preview::RULES)
            .collect()
    );
}

#[test]
fn corpus_readiness_rejects_vacuous_and_control_only_coverage() {
    let rule = RAW_SQL_INTERP.id();
    let mut row = CorpusRow::default();
    assert_eq!(row.blockers(), ["no non-control shared positive"]);
    let report = Report {
        shared: BTreeSet::from([(rule, 2)]),
        ..Report::default()
    };
    row.observe(rule, &report, true);
    assert_eq!(row.shared, 1);
    assert_eq!(row.blockers(), ["no non-control shared positive"]);
    row.observe(rule, &report, false);
    assert_eq!(row.non_control_shared, 1);
    assert!(row.blockers().is_empty());
    row.record_handoff_deltas = 1;
    assert_eq!(row.blockers(), ["full-record handoff rejected"]);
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
    assert_eq!(
        validation_row.blockers(),
        [
            "legacy-only keys",
            "unassessed legacy keys",
            "preview-only keys",
            "conditional evidence",
            "multiple witnesses",
            "incomplete files"
        ]
    );
    let failed = Report {
        parse_failed: true,
        ..Report::default()
    };
    sql_row.observe(sql, &failed, false);
    assert_eq!(sql_row.blockers(), ["incomplete files"]);
}

#[test]
fn every_migrated_rule_has_a_negative_comparison_control() {
    let cases = [
        (
            RAW_SQL_INTERP.id(),
            r#"fn f(db: Db, input: i32) {
    db.execute_prepared("SELECT * FROM items WHERE id = ?", input);
    db.execute_unprepared("SELECT 1");
}"#,
        ),
        (
            "P-CHECK-THEN-UNWRAP",
            r#"fn f(value: Option<u8>) {
    if let Some(item) = value { consume(item); }
}"#,
        ),
        (
            "P-RUST-INVERTED-RESULT-GUARD",
            r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Err(error); }
    Ok(())
}"#,
        ),
        (
            "P-RUST-IGNORED-VALIDATION-RESULT",
            r#"fn f(input: Input) -> Result<(), E> {
    validate(&input)?;
    Ok(())
}"#,
        ),
        (
            "P-RUST-VALIDATION-BEFORE-SUCCESS",
            r#"fn f(input: Input) -> Result<(), E> {
    let decision = validate(&input);
    if !decision { return Err(error); }
    Ok(())
}"#,
        ),
        (
            "P-RUST-GUARD-TARGET-MISMATCH",
            r#"fn f(actor: Input, target: Input) -> Result<(), E> {
    if !authorize(actor) { return Err(error); }
    if !authorize(target) { return Err(error); }
    save(target)?;
    Ok(())
}"#,
        ),
        (
            "P-RUST-MUTATION-BEFORE-VALIDATION",
            r#"fn f(input: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    save(input)?;
    Ok(())
}"#,
        ),
        (
            "P-RUST-VALIDATION-RESULT-REPLACED",
            r#"fn f(input: Input) {
    let mut decision = validate(input);
    consume(decision);
    decision = true;
}"#,
        ),
        (
            "P-RUST-STALE-VALIDATION",
            r#"fn f(mut input: Input, other: Input) -> Result<(), E> {
    if !validate(input) { return Err(error); }
    input = other;
    if !validate(input) { return Err(error); }
    save(input)?;
    Ok(())
}"#,
        ),
    ];
    let mut covered = BTreeSet::new();
    for (rule, source) in cases {
        assert!(covered.insert(rule), "duplicate negative control: {rule}");
        let report = compare(Path::new("src/service.rs"), source);
        assert!(!report.parse_failed, "{rule}: {report:?}");
        assert!(
            report
                .shared
                .iter()
                .chain(&report.legacy_only)
                .chain(&report.unassessed_legacy)
                .chain(&report.preview_only)
                .chain(&report.excluded)
                .all(|(id, _)| *id != rule),
            "{rule}: unexpected finding: {report:?}"
        );
        assert!(
            report.witnesses.iter().all(|witness| witness.key.0 != rule),
            "{rule}: unexpected witness: {report:?}"
        );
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
    assert_eq!(
        covered,
        std::iter::once(RAW_SQL_INTERP.id())
            .chain(validation_preview::RULES)
            .collect()
    );
}

#[test]
fn evidence_retains_guard_uncertainty_and_original_multiline_anchor() {
    let source = "fn f(value: Result<(), E>) -> Result<(), E> {\n    if\n        value.is_err()\n    { return Ok(()); }\n    Err(error)\n}";
    let rule = "P-RUST-INVERTED-RESULT-GUARD";
    let key = (rule, 2);
    let report = compare(Path::new("src/service.rs"), source);
    assert!(report.shared.contains(&key), "{report:?}");
    assert!(report.witnesses.iter().any(|witness| witness.key == key
        && &source[witness.anchor..witness.anchor + 2] == "if"
        && &source[witness.source.clone()] == "value.is_err()"
        && witness.guard_uncertain == Some(true)));
    assert!(report.uncertain_guards.contains(&key));
    let (owners, keys) = report.rehearsal(&BTreeSet::from([rule]));
    assert_eq!(owners[rule], Producer::Legacy);
    assert!(keys.contains(&key));
}

#[test]
fn multiple_sql_origins_are_not_multiple_sink_occurrences() {
    let source = r#"fn f(db: Db, flag: bool, value: i32) {
    let sql;
    if flag { sql = format!("SELECT {}", value); }
    else { sql = format!("DELETE {}", value); }
    db.execute_unprepared(&sql);
}"#;
    let rule = RAW_SQL_INTERP.id();
    let report = compare(Path::new("src/service.rs"), source);
    assert!(
        report.multiple_sql_origins.contains(&(rule, 5)),
        "{report:?}"
    );
    assert!(
        !report
            .multiple_evidence
            .iter()
            .any(|(key, _)| *key == (rule, 5))
    );
    assert_eq!(
        report
            .witnesses
            .iter()
            .filter(|w| w.key == (rule, 5) && !w.excluded)
            .count(),
        2
    );
    let mut row = CorpusRow::default();
    row.observe(rule, &report, false);
    assert!(row.blockers().contains(&"multiple SQL origins"));
}

#[test]
fn legacy_multiplicity_and_guard_uncertainty_independently_block_rehearsal() {
    let rule = "P-RUST-IGNORED-VALIDATION-RESULT";
    let source = "fn f() { validate(); authorize(); }";
    let report = compare(Path::new("src/service.rs"), source);
    assert_eq!(report.legacy_multiple.get(&(rule, 1)), Some(&2));
    let mut synthetic = Report {
        shared: BTreeSet::from([(rule, 1)]),
        legacy_multiple: report.legacy_multiple,
        ..Report::default()
    };
    let approved = BTreeSet::from([rule]);
    assert_eq!(synthetic.rehearsal(&approved).0[rule], Producer::Legacy);
    synthetic.legacy_multiple.clear();
    assert_eq!(synthetic.rehearsal(&approved).0[rule], Producer::Preview);
    synthetic.uncertain_guards.insert((rule, 1));
    assert_eq!(synthetic.rehearsal(&approved).0[rule], Producer::Legacy);
}

#[test]
fn oversized_root_does_not_remove_completed_root_evidence_or_legacy_fallback() {
    // A single oversized root exceeds the existing per-root traversal
    // ceiling. Separate earlier and later roots exercise file-level fallback
    // without lowering production limits or introducing a test-only policy.
    let mut source = String::from(
        "fn first(db: Db, value: i32) {\n    db.execute_unprepared(&format!(\"SELECT {}\", value));\n}\nfn oversized(db: Db, value: i32) {\n",
    );
    for _ in 0..8_193 {
        source.push_str("    0;\n");
    }
    source.push_str("    db.execute_unprepared(&format!(\"SELECT {}\", value));\n}\n");
    let path = Path::new("src/service.rs");
    let report = compare(path, &source);
    let rule = RAW_SQL_INTERP.id();
    assert!(report.sql_incomplete, "{report:?}");
    assert!(report.shared.contains(&(rule, 2)));
    assert!(report.unassessed_legacy.contains(&(rule, 8_198)));
    assert!(report.legacy_only.iter().all(|(id, _)| *id != rule));
    let approved = std::iter::once(rule)
        .chain(validation_preview::RULES)
        .collect();
    let (owners, keys) = report.rehearsal(&approved);
    assert_eq!(owners[rule], Producer::Legacy);
    assert_eq!(keys, Observed::scan(path, &source).legacy);
}

#[test]
fn shared_ast_line_requires_matching_primary_byte_anchors() {
    let rule = "P-RUST-IGNORED-VALIDATION-RESULT";
    let key = (rule, 2);
    let source = "fn f() {\n    let café = 1; validate();\n}";
    let path = Path::new("src/service.rs");
    let observed = Observed::scan(path, source);
    let anchor = source.find("validate").unwrap();
    assert_eq!(observed.legacy_anchors.get(&key), Some(&vec![Some(anchor)]));
    let mut report = compare(path, source);
    assert!(report.shared.contains(&key), "{report:?}");
    assert!(!report.anchor_deltas.contains_key(&key), "{report:?}");
    // A different expression on the same line is not exact parity.
    let witness = report.witnesses.iter_mut().find(|w| w.key == key).unwrap();
    witness.anchor = source.find("café").unwrap();
    report.reconcile_anchors(&observed);
    assert_eq!(
        report.anchor_deltas[&key],
        (vec![Some(anchor)], vec![source.find("café").unwrap()])
    );
    assert_eq!(
        report.rehearsal(&BTreeSet::from([rule])).0[rule],
        Producer::Legacy
    );
    let mut row = CorpusRow::default();
    row.observe(rule, &report, false);
    assert!(
        row.blockers()
            .contains(&"different or unavailable primary anchors")
    );
}

#[test]
fn lexical_anchors_track_actual_positive_occurrences_not_first_call_text() {
    let source = r#"fn f(db: Db, value: i32, option: Option<u8>) {
    db.execute_unprepared("SELECT 1"); db.execute_unprepared(&format!("SELECT {}", value));
    if option.is_some() { option.unwrap(); }
}"#;
    let path = Path::new("src/service.rs");
    let observed = Observed::scan(path, source);
    let sql = (RAW_SQL_INTERP.id(), 2);
    let guard = ("P-CHECK-THEN-UNWRAP", 3);
    let sql_anchor = source.rfind(".execute_unprepared").unwrap();
    let guard_anchor = source.find("option.is_some()").unwrap();
    assert_eq!(
        observed.legacy_anchors.get(&sql),
        Some(&vec![Some(sql_anchor)])
    );
    assert_eq!(
        observed.legacy_anchors.get(&guard),
        Some(&vec![Some(guard_anchor)])
    );
    let mut report = compare(path, source);
    assert!(
        report.shared.contains(&sql) && report.shared.contains(&guard),
        "{report:?}"
    );
    assert!(
        !report.anchor_deltas.contains_key(&sql) && !report.anchor_deltas.contains_key(&guard),
        "{report:?}"
    );
    report
        .witnesses
        .iter_mut()
        .find(|w| w.key == sql)
        .unwrap()
        .anchor = source.find(".execute_unprepared").unwrap();
    report.reconcile_anchors(&observed);
    assert!(report.anchor_deltas.contains_key(&sql));
    assert!(!report.anchor_deltas.contains_key(&guard));
    assert_eq!(
        report.rehearsal(&BTreeSet::from([sql.0])).0[sql.0],
        Producer::Legacy
    );
}

#[test]
fn legacy_lexical_guard_keeps_negation_and_original_byte_offset() {
    let source = "fn f(value: Option<u8>) {\r\n    let café = 1; if !value.is_some() { value.unwrap(); }\r\n}";
    let key = ("P-CHECK-THEN-UNWRAP", 2);
    let observed = Observed::scan(Path::new("src/service.rs"), source);
    assert_eq!(
        observed.legacy_anchors.get(&key),
        Some(&vec![source.find("!value.is_some()")])
    );
}

#[test]
fn matching_primary_anchor_does_not_hide_a_different_validation_source() {
    let rule = "P-RUST-VALIDATION-BEFORE-SUCCESS";
    let source = "fn f(input: Input) -> Result<(), E> {\n    let decision = validate(&input);\n    Ok(())\n}";
    let path = Path::new("src/service.rs");
    let key = (rule, 3);
    let observed = Observed::scan(path, source);
    let mut report = compare(path, source);
    assert!(report.shared.contains(&key), "{report:?}");
    assert!(
        !report.anchor_deltas.contains_key(&key) && !report.endpoint_deltas.contains_key(&key),
        "{report:?}"
    );
    let witness = report.witnesses.iter_mut().find(|w| w.key == key).unwrap();
    let other = source.find("decision").unwrap();
    witness.source = other..other + "decision".len();
    report.reconcile_endpoints(&observed);
    assert!(report.endpoint_deltas.contains_key(&key));
    assert!(!report.anchor_deltas.contains_key(&key));
    assert_eq!(
        report.rehearsal(&BTreeSet::from([rule])).0[rule],
        Producer::Legacy
    );
    let mut row = CorpusRow::default();
    row.observe(rule, &report, false);
    assert!(
        row.blockers()
            .contains(&"different or unavailable source/sink endpoints")
    );
}

#[test]
fn lexical_endpoints_follow_alias_origin_and_unique_guard_sink() {
    let source = r#"fn f(db: Db, value: i32, option: Option<u8>) {
    let sql = format!("SELECT {}", value);
    let alias = sql.clone();
    db.execute_unprepared(&alias);
    if option.is_some() { option.unwrap(); }
}"#;
    let path = Path::new("src/service.rs");
    let observed = Observed::scan(path, source);
    let sql = (RAW_SQL_INTERP.id(), 4);
    let guard = ("P-CHECK-THEN-UNWRAP", 5);
    for (key, origin, sink) in [
        (sql, "format!(\"SELECT {}\", value)", "execute_unprepared"),
        (guard, "option.is_some()", "unwrap"),
    ] {
        let entries = &observed.legacy_endpoints[&key];
        assert_eq!(entries.len(), 1);
        let (from, to) = entries[0].1.as_ref().unwrap();
        assert_eq!(&source[from.clone()], origin);
        assert_eq!(&source[to.clone()], sink);
    }
    let mut report = compare(path, source);
    assert!(
        report.shared.contains(&sql) && report.shared.contains(&guard),
        "{report:?}"
    );
    assert!(
        !report.endpoint_deltas.contains_key(&sql) && !report.endpoint_deltas.contains_key(&guard),
        "{report:?}"
    );
    let witness = report.witnesses.iter_mut().find(|w| w.key == sql).unwrap();
    let unrelated = source.find("alias").unwrap();
    witness.source = unrelated..unrelated + "alias".len();
    report.reconcile_endpoints(&observed);
    assert!(report.endpoint_deltas.contains_key(&sql));
}

#[test]
fn lexical_ambiguous_origins_and_sinks_do_not_claim_endpoint_parity() {
    let source = r#"fn f(db: Db, value: i32, option: Option<u8>) {
    let mut sql = format!("SELECT {}", value);
    sql.push_str(&format!("{}", value));
    db.execute_unprepared(&sql);
    if option.is_some() { option.unwrap(); option.unwrap(); }
}"#;
    let observed = Observed::scan(Path::new("src/service.rs"), source);
    for key in [(RAW_SQL_INTERP.id(), 4), ("P-CHECK-THEN-UNWRAP", 5)] {
        assert!(observed.legacy.contains(&key));
        assert!(observed.legacy_endpoints[&key][0].1.is_none());
    }
}

#[cfg(test)]
fn csv_bytes(findings: &[Finding]) -> Vec<u8> {
    let mut bytes = Vec::new();
    crate::report::csv(findings, &mut bytes).unwrap();
    bytes
}

#[test]
fn full_finding_handoff_preserves_public_metadata_and_unselected_rules() {
    let source = r#"fn f(db: Db, input: i32, option: Option<u8>) {
    db.execute_unprepared(&format!("SELECT {}", input));
    if option.is_some() { option.unwrap(); }
    validate(input);
    let _ = async { consume(); };
}"#;
    let path = Path::new("src/service.rs");
    let (observed, findings) = Observed::scan_with_findings(path, source);
    let report = compare_observed(source, &observed);
    let sql = RAW_SQL_INTERP.id();
    let ignored = "P-RUST-IGNORED-VALIDATION-RESULT";
    let guard = "P-CHECK-THEN-UNWRAP";
    // Approve only SQL and ignored validation; all other findings must
    // survive regardless of the preview's coverage of the async block.
    let (owners, records) = rehearse_findings(&report, &findings, &BTreeSet::from([sql, ignored]));
    assert_eq!(owners[guard], Producer::Legacy);
    assert!(
        findings
            .iter()
            .any(|f| f.pattern_id == crate::catalog::rule::RUST_DISCARDED_ASYNC_BLOCK.id())
    );
    assert_eq!(
        records
            .iter()
            .map(|(finding, _)| *finding)
            .collect::<Vec<_>>(),
        findings.iter().collect::<Vec<_>>()
    );
    for (finding, witness) in &records {
        if owners.get(finding.pattern_id) == Some(&Producer::Preview) {
            assert_eq!(witness.unwrap().key, (finding.pattern_id, finding.line));
        } else {
            assert!(witness.is_none());
        }
    }
    let expected = serde_json::to_value(&findings).unwrap();
    let projected = records
        .iter()
        .map(|(finding, _)| *finding)
        .collect::<Vec<_>>();
    assert_eq!(serde_json::to_value(&projected).unwrap(), expected);
    assert_eq!(
        csv_bytes(&findings),
        csv_bytes(&projected.into_iter().cloned().collect::<Vec<_>>())
    );
}

#[test]
fn full_finding_handoff_falls_back_for_whole_rule_on_missing_or_duplicate_record() {
    let source = "fn f() {\n    validate();\n    authorize();\n}";
    let path = Path::new("src/service.rs");
    let rule = "P-RUST-IGNORED-VALIDATION-RESULT";
    let (observed, findings) = Observed::scan_with_findings(path, source);
    let mut report = compare_observed(source, &observed);
    let approved = BTreeSet::from([rule]);
    assert_eq!(
        rehearse_findings(&report, &findings, &approved).0[rule],
        Producer::Preview,
        "{report:?}"
    );
    let mut duplicated = findings.clone();
    duplicated.push(
        findings
            .iter()
            .find(|f| f.pattern_id == rule)
            .unwrap()
            .clone(),
    );
    let (owners, records) = rehearse_findings(&report, &duplicated, &approved);
    assert_eq!(owners[rule], Producer::Legacy);
    assert_eq!(records.len(), duplicated.len());
    assert!(records.iter().all(|(_, witness)| witness.is_none()));
    report.witnesses.retain(|w| w.key != (rule, 2));
    let (owners, records) = rehearse_findings(&report, &findings, &approved);
    assert_eq!(owners[rule], Producer::Legacy);
    assert_eq!(records.len(), findings.len());
    assert!(records.iter().all(|(_, witness)| witness.is_none()));
}

#[test]
fn sql_preview_independently_renders_public_record_and_preserves_order() {
    let source = r#"fn f(db: Db, input: i32) {
    validate(input);
    db.execute_unprepared(&format!("SELECT {}", input)); // preserve source masking
}"#;
    let path = Path::new("src/service.rs");
    let (observed, findings) = Observed::scan_with_findings(path, source);
    let report = compare_observed(source, &observed);
    let rule = RAW_SQL_INTERP.id();
    let projected = flow_preview::project_findings(path, source, &report.witnesses).unwrap();
    assert_eq!(projected.len(), 1);
    assert_eq!(
        projected[0].content,
        r#"db.execute_unprepared(&format!("SELECT {}", input));"#
    );
    assert_eq!(
        projected[0],
        *findings.iter().find(|f| f.pattern_id == rule).unwrap()
    );
    let (owner, records) =
        rehearse_sql_records(path, source, &report, &findings, &BTreeSet::from([rule]));
    assert_eq!(owner, Producer::Preview, "{report:?}");
    assert_eq!(records, findings);
    assert_eq!(
        serde_json::to_value(&records).unwrap(),
        serde_json::to_value(&findings).unwrap()
    );
    assert_eq!(csv_bytes(&records), csv_bytes(&findings));
    let (owner, records) = rehearse_sql_records(path, source, &report, &findings, &BTreeSet::new());
    assert_eq!(owner, Producer::Legacy);
    assert_eq!(records, findings);
}

#[test]
fn sql_record_handoff_rejects_metadata_drift_and_invalid_evidence() {
    let source = r#"fn f(db: Db, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
}"#;
    let path = Path::new("src/service.rs");
    let (observed, mut findings) = Observed::scan_with_findings(path, source);
    let mut report = compare_observed(source, &observed);
    let rule = RAW_SQL_INTERP.id();
    let approved = BTreeSet::from([rule]);
    assert_eq!(
        rehearse_sql_records(path, source, &report, &findings, &approved).0,
        Producer::Preview
    );
    findings
        .iter_mut()
        .find(|f| f.pattern_id == rule)
        .unwrap()
        .message
        .push_str(" drift");
    let (owner, records) = rehearse_sql_records(path, source, &report, &findings, &approved);
    assert_eq!(owner, Producer::Legacy);
    assert_eq!(records, findings);
    let witness = report
        .witnesses
        .iter_mut()
        .find(|w| w.key.0 == rule)
        .unwrap();
    witness.sink = 0..2;
    assert!(flow_preview::project_findings(path, source, &report.witnesses).is_none());
}

#[test]
fn independent_validation_projection_distinguishes_guard_mismatch_variants() {
    let source = r#"fn f(first: Option<u8>, second: Option<u8>) -> Option<u8> {
    if first.is_none() { return None; }
    let value = second.unwrap();
    Some(value)
}"#;
    let path = Path::new("src/service.rs");
    let rule = "P-RUST-GUARD-TARGET-MISMATCH";
    let (observed, findings) = Observed::scan_with_findings(path, source);
    let report = compare_observed(source, &observed);
    let records =
        validation_preview::project_findings(path, source, rule, &report.witnesses).unwrap();
    assert_eq!(records.len(), 1, "{report:?}");
    assert_eq!(records[0].severity, super::Severity::Medium);
    assert_eq!(
        &records[0],
        findings.iter().find(|f| f.pattern_id == rule).unwrap()
    );
}

#[test]
fn independent_handoff_keeps_other_rules_when_validation_metadata_drifts() {
    let source = r#"fn f(db: Db, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
    validate(input);
}"#;
    let path = Path::new("src/service.rs");
    let (observed, mut findings) = Observed::scan_with_findings(path, source);
    let report = compare_observed(source, &observed);
    let sql = RAW_SQL_INTERP.id();
    let validation = "P-RUST-IGNORED-VALIDATION-RESULT";
    let approved = BTreeSet::from([sql, validation]);
    let (owners, records) = rehearse_records(path, source, &report, &findings, &approved);
    assert_eq!(owners[sql], Producer::Preview, "{report:?}");
    assert_eq!(owners[validation], Producer::Preview, "{report:?}");
    assert_eq!(records, findings);
    findings
        .iter_mut()
        .find(|f| f.pattern_id == validation)
        .unwrap()
        .message
        .push_str(" drift");
    let (owners, records) = rehearse_records(path, source, &report, &findings, &approved);
    assert_eq!(owners[sql], Producer::Preview);
    assert_eq!(owners[validation], Producer::Legacy);
    assert_eq!(records, findings);
}

#[test]
fn production_entrypoint_preserves_legacy_defaults_and_explicit_approval() {
    let source = r#"fn f(db: Db, input: i32) {
    db.execute_unprepared(&format!("SELECT {}", input));
    validate(input);
}"#;
    let path = Path::new("src/service.rs");
    let dependencies = BTreeSet::from(["test_helper".to_owned()]);
    let legacy = super::scan_crate_source_observed(
        path,
        source,
        &dependencies,
        false,
        |_, _, _, _| {},
        |_, _, _, _| {},
    );
    assert_eq!(
        super::scan_crate_source_with_status(path, source, &dependencies),
        legacy
    );
    let approved = [RAW_SQL_INTERP.id(), "P-RUST-IGNORED-VALIDATION-RESULT"];
    assert_eq!(
        super::scan_with_approved_dataflow(path, source, &dependencies, &approved),
        legacy
    );
    let malformed = "fn f() { validate();";
    assert_eq!(
        super::scan_with_approved_dataflow(path, malformed, &dependencies, &approved),
        super::scan_crate_source_with_status(path, malformed, &dependencies)
    );
}

#[test]
fn invalid_comparison_disables_every_approved_rule() {
    let rule = RAW_SQL_INTERP.id();
    let mut report = Report {
        shared: BTreeSet::from([(rule, 1)]),
        witnesses: vec![Witness {
            key: (rule, 1),
            source: 0..1,
            sink: 0..1,
            excluded: false,
            anchor: usize::MAX,
            conditional: false,
            guard_uncertain: None,
        }],
        ..Report::default()
    };
    report.reconcile_witnesses("x");
    assert!(report.invalid_comparison);
    assert_eq!(
        report.rehearsal(&BTreeSet::from([rule])).0[rule],
        Producer::Legacy
    );
}
