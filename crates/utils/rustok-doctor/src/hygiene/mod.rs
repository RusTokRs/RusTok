use crate::catalog::{Rule, rule::*};

// Compile each pattern once, then give each scanner thread its own search
// cache. Regex::clone shares the compiled read-only automata. Rc handles
// local references without cross-thread reference-count contention.
macro_rules! re {
    ($pattern:expr) => {{
        static REGEX: std::sync::LazyLock<::regex::Regex> =
            std::sync::LazyLock::new(|| ::regex::Regex::new($pattern).expect("valid hygiene rule"));
        std::thread_local! {
            static LOCAL: std::rc::Rc<::regex::Regex> = std::rc::Rc::new((*REGEX).clone());
        }
        LOCAL.with(std::rc::Rc::clone)
    }};
}

mod ast;
#[cfg(test)]
mod cache_generation_preview;
#[cfg(test)]
mod chrono_expiry_preview;
#[cfg(test)]
mod join_result_preview;
#[cfg(test)]
mod media_page_preview;
pub(crate) mod pagination_preview;
mod parity_preview;
mod sql;
mod validation_preview;

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use regex::Regex;
use serde::Serialize;

use crate::source;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Severity {
    #[serde(rename = "P0-CRITICAL")]
    Critical,
    #[serde(rename = "P1-HIGH")]
    High,
    #[serde(rename = "P2-MEDIUM")]
    Medium,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    High,
    Heuristic,
}

/// Identifies the producer and the compiler location when available.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Evidence {
    Lexical,
    Ast,
    Rustc { code: String, column: usize },
    Clippy { code: String, column: usize },
}

impl Evidence {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Lexical => "lexical",
            Self::Ast => "AST",
            Self::Rustc { code, .. } | Self::Clippy { code, .. } => code,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub pattern_id: &'static str,
    pub rule_name: &'static str,
    pub severity: Severity,
    pub confidence: Confidence,
    pub file: String,
    pub line: usize,
    pub content: String,
    pub message: String,
    pub suggested_fix: Option<String>,
    pub evidence: Evidence,
}

// Before materialization, charge the record slot and the text lengths
// that will be copied. Once selected findings own their Strings, account
// their allocated capacity separately from this preflight estimate.
pub(crate) fn finding_bytes(file: &str, content: &str, message: &str, fix: Option<&str>) -> usize {
    std::mem::size_of::<Finding>()
        .saturating_add(file.len())
        .saturating_add(content.len())
        .saturating_add(message.len())
        .saturating_add(fix.map_or(0, str::len))
}

impl Finding {
    pub(crate) fn accounted_bytes(&self) -> usize {
        let code_bytes = match &self.evidence {
            Evidence::Lexical | Evidence::Ast => 0,
            Evidence::Rustc { code, .. } | Evidence::Clippy { code, .. } => code.capacity(),
        };
        let fix_bytes = self.suggested_fix.as_ref().map_or(0, String::capacity);
        std::mem::size_of::<Self>()
            .saturating_add(self.file.capacity())
            .saturating_add(self.content.capacity())
            .saturating_add(self.message.capacity())
            .saturating_add(fix_bytes)
            .saturating_add(code_bytes)
    }
}

// One public diagnostic contract per migrated rule variant. Detection and
// evidence selection remain independent between legacy and dataflow.
mod flow_diagnostics {
    use super::{Rule, Severity};
    use crate::catalog::rule::*;

    #[derive(Clone, Copy)]
    pub(super) struct Contract {
        pub(super) rule: Rule,
        pub(super) name: &'static str,
        pub(super) severity: Severity,
        pub(super) message: &'static str,
        pub(super) fix: &'static str,
    }

    pub(super) const INVERTED_RESULT_GUARD: Contract = Contract {
        rule: RUST_INVERTED_RESULT_GUARD,
        name: "Result Guard Returns Opposite Outcome",
        severity: Severity::High,
        message: "A direct is_err guard returns Ok(()) or an is_ok guard returns Err. The visible return reverses the conventional result status.",
        fix: "Verify the owner contract and polarity. Preserve deliberate recovery, compensation, or error translation; otherwise propagate the correct outcome.",
    };

    pub(super) const IGNORED_VALIDATION_RESULT: Contract = Contract {
        rule: RUST_IGNORED_VALIDATION_RESULT,
        name: "Validation-Like Call Result Discarded",
        severity: Severity::High,
        message: "A validation- or admission-shaped call is used as a statement or assigned to a wildcard, without visible propagation or inspection of its result.",
        fix: "Verify the actual return contract. Propagate errors or enforce the boolean decision; retain intentional unit-returning or side-effect-only validation.",
    };

    pub(super) const VALIDATION_BEFORE_SUCCESS: Contract = Contract {
        rule: RUST_VALIDATION_BEFORE_SUCCESS,
        name: "Named Validation Result Before Unconditional Success",
        severity: Severity::High,
        message: "A validation-like result is bound to a name immediately before returning Ok(()), without inspecting or propagating it.",
        fix: "Review the actual validation contract. Enforce the returned decision or propagate its error; retain intentional unit-returning validation and explicitly justified success policies.",
    };

    pub(super) const ADMISSION_TARGET_MISMATCH: Contract = Contract {
        rule: RUST_GUARD_TARGET_MISMATCH,
        name: "Admission Check and Mutation Use Different Names",
        severity: Severity::High,
        message: "A rejecting authorization-like guard checks one simple argument, but the immediately following mutation uses a different one.",
        fix: "Verify that the admission decision covers the actual mutation target and tenant/scope. An actor, parent or capability may deliberately differ from the target; names alone cannot prove a bypass.",
    };

    pub(super) const UNWRAP_TARGET_MISMATCH: Contract = Contract {
        rule: RUST_GUARD_TARGET_MISMATCH,
        name: "Guard and Unwrap Use Different Names",
        severity: Severity::Medium,
        message: "An early rejection guard checks one named Option/Result-like receiver, but the next unwrap or expect consumes a different receiver.",
        fix: "Verify which value the guard is meant to protect. Use the matching checked value or establish an independent invariant for the consumed receiver.",
    };

    pub(super) const MUTATION_BEFORE_VALIDATION: Contract = Contract {
        rule: RUST_MUTATION_BEFORE_VALIDATION,
        name: "Mutation Precedes Rejecting Validation",
        severity: Severity::High,
        message: "A mutation-shaped call propagates its own error before a rejecting validation/admission guard checks the same simple argument.",
        fix: "Verify whether this check is a precondition or postcondition. Enforce preconditions before side effects; for postconditions preserve transactional rollback or explicit recovery.",
    };

    pub(super) const VALIDATION_RESULT_REPLACED: Contract = Contract {
        rule: RUST_VALIDATION_RESULT_REPLACED,
        name: "Validation Result Replaced With Boolean",
        severity: Severity::High,
        message: "A validation-like result is bound and immediately replaced with a boolean literal under the same name.",
        fix: "Check whether the original decision should control admission. Keep deliberate policy overrides explicit and independently justified.",
    };

    pub(super) const STALE_VALIDATION: Contract = Contract {
        rule: RUST_STALE_VALIDATION,
        name: "Checked Value Replaced Before Mutation",
        severity: Severity::High,
        message: "A validation-like check covers an earlier value of a simple name that is replaced before the mutation uses it, without a fresh visible check.",
        fix: "Validate the final target/value or bind the validated value to the operation. Check intentional normalization and any invariant preserved by the replacement.",
    };

    pub(super) const RAW_SQL: Contract = Contract {
        rule: RAW_SQL_INTERP,
        name: "Unprepared SQL Interpolation",
        severity: Severity::Critical,
        message: "Unprepared SQL contains formatted values. Verify their origin and parameterize query data.",
        fix: "Statement::from_sql_and_values(db.get_database_backend(), sql, values)",
    };

    pub(super) fn check_then_unwrap(var: &str) -> (&'static str, Severity, String, String) {
        (
            "Check-Then-Unwrap Anti-Pattern",
            Severity::High,
            format!(
                "Check-then-unwrap pattern on '{var}'. Checking with .is_some() or .is_ok() followed by .unwrap() or .expect() bypasses type safety and risks panics."
            ),
            format!(
                "Use idiomatic pattern matching 'if let Some(val) = {var}' or 'if let Ok(val) = {var}'."
            ),
        )
    }
}

// Full diagnostic lines are part of the public evidence and the baseline
// identity. Bound their materialization without truncating either identity.
// Like the independently bounded Cargo import, this is accounted storage,
// not a guarantee of the analyzer's total heap or aggregate report size.
const MAX_NATIVE_FINDING_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ScanFailure {
    Incomplete(String),
    FindingEvidenceLimit { line: usize },
}

impl std::fmt::Display for ScanFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Incomplete(message) => f.write_str(message),
            Self::FindingEvidenceLimit { line } => write!(
                f,
                "line {line}: native finding evidence exceeds {MAX_NATIVE_FINDING_BYTES} byte budget"
            ),
        }
    }
}

struct Scan<'a> {
    file: String,
    lines: &'a [source::SourceLine<'a>],
    code: &'a str,
    syntax: &'a str,
    findings: Vec<Finding>,
    remaining_finding_bytes: usize,
    finding_limit_line: Option<usize>,
    test_file: bool,
    build_file: bool,
    migration: bool,
    vendored: bool,
    services: bool,
    error_file: bool,
    cli_file: bool,
}

impl<'a> Scan<'a> {
    // Match the previous join("\n") semantics, without copying the lines or
    // including the newline after the last selected line.
    fn window_range(&self, index: usize, count: usize) -> std::ops::Range<usize> {
        let end = index.saturating_add(count).min(self.lines.len());
        let start = self
            .lines
            .get(index)
            .map_or(self.syntax.len(), |line| line.start);
        let finish = if index < end {
            let last = &self.lines[end - 1];
            last.start + last.original.len()
        } else {
            start
        };
        start..finish
    }

    fn syntax_window(&self, index: usize, count: usize) -> &'a str {
        &self.syntax[self.window_range(index, count)]
    }

    fn code_window(&self, index: usize, count: usize) -> &'a str {
        &self.code[self.window_range(index, count)]
    }

    fn reserve_finding(
        &mut self,
        line: usize,
        content: &str,
        message: &str,
        fix: &str,
    ) -> Result<(), ScanFailure> {
        if let Some(failure) = self.finding_failure() {
            return Err(failure);
        }
        // Charge retained payload and record slots before cloning the source
        // line or file name. Saturating arithmetic fails closed on overflow.
        let cost = finding_bytes(&self.file, content, message, Some(fix));
        let Some(remaining) = self.remaining_finding_bytes.checked_sub(cost) else {
            self.finding_limit_line = Some(line);
            return Err(ScanFailure::FindingEvidenceLimit { line });
        };
        self.remaining_finding_bytes = remaining;
        Ok(())
    }

    fn finding_failure(&self) -> Option<ScanFailure> {
        self.finding_limit_line
            .map(|line| ScanFailure::FindingEvidenceLimit { line })
    }

    fn add(
        &mut self,
        line: usize,
        pattern_id: Rule,
        rule_name: &'static str,
        severity: Severity,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) {
        if self.finding_limit_line.is_some() {
            return;
        }
        let message = message.into();
        let fix = fix.into();
        let source_line = &self.lines[line - 1];
        // Comment-marker observations have always exposed the original line
        // (including comments); all other native observations use masked code.
        let content = if pattern_id == UNFINISHED_CODE || pattern_id == SLOP_COMMENT {
            source_line.original.trim()
        } else {
            source_line.code.trim()
        };
        if self.reserve_finding(line, content, &message, &fix).is_err() {
            return;
        }
        self.findings.push(Finding {
            pattern_id: pattern_id.id(),
            rule_name,
            severity,
            confidence: if pattern_id == ZERO_INCLUDE
                || pattern_id == MIGRATION_PANIC
                || pattern_id == DEV_DEP_PROD_LEAK
            {
                Confidence::High
            } else {
                Confidence::Heuristic
            },
            file: self.file.clone(),
            line,
            content: content.to_owned(),
            message,
            suggested_fix: Some(fix),
            evidence: Evidence::Lexical,
        });
    }

    fn has_invariant(&self, index: usize, text: &str) -> bool {
        let in_method_chain = text.trim_start().starts_with('.');
        for prev in self.lines[..index].iter().rev().take(8) {
            let code_trim = prev.syntax.trim();
            let comment_trim = prev.comment.trim();
            // A trailing explanation of an already completed statement
            // cannot justify the next statement. Only unfinished method
            // chains may carry a rationale on a line with actual code.
            if in_method_chain {
                if code_trim.ends_with(';') || code_trim.ends_with('}') {
                    break;
                }
            } else if !prev.code.trim().is_empty() {
                break;
            }
            if comment_trim.contains("INVARIANT:")
                || comment_trim.contains("physically guaranteed:")
            {
                return true;
            }
        }
        false
    }
}

fn closing(open: u8) -> Option<u8> {
    match open {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        _ => None,
    }
}

fn discarded_result_propagates(statement: &str) -> Option<bool> {
    let mut delimiters = Vec::new();
    for (offset, byte) in statement.bytes().enumerate() {
        if let Some(end) = closing(byte) {
            delimiters.push(end);
        } else if delimiters.last() == Some(&byte) {
            delimiters.pop();
        } else if byte == b';' && delimiters.is_empty() {
            return Some(statement[..offset].trim_end().ends_with('?'));
        }
    }
    None
}

fn bare_result_error_type(line: &str) -> Option<&'static str> {
    let mut search_from = 0;
    while let Some(idx) = line[search_from..].find("Result<") {
        let actual_idx = search_from + idx;
        let start = actual_idx + "Result<".len();
        let mut depth = 1usize;
        let mut comma_idx = None;
        let mut end_idx = None;

        for (offset, byte) in line[start..].bytes().enumerate() {
            match byte {
                b'<' => depth += 1,
                b'>' => {
                    depth -= 1;
                    if depth == 0 {
                        end_idx = Some(start + offset);
                        break;
                    }
                }
                b',' if depth == 1 => {
                    comma_idx = Some(start + offset);
                }
                _ => {}
            }
        }

        if let (Some(comma), Some(end)) = (comma_idx, end_idx) {
            let err_type = line[comma + 1..end].trim();
            if err_type == "String" {
                return Some("String");
            } else if err_type == "&str" || err_type == "&'static str" {
                return Some("&str");
            } else if err_type == "anyhow::Error" {
                return Some("anyhow::Error");
            }
        }

        search_from = actual_idx + "Result<".len();
    }
    None
}

fn json_decode_defaults(syntax: &str, first_line_len: usize) -> bool {
    let decode = re!(r"\bserde_json\s*::\s*from_(?:value|str|slice)\s*(?:::<[\w\s:,<>]+>)?\s*\(");
    for found in decode
        .find_iter(syntax)
        .take_while(|found| found.start() < first_line_len)
    {
        let mut delimiters = vec![b')'];
        for (relative, byte) in syntax.as_bytes()[found.end()..].iter().copied().enumerate() {
            if let Some(end) = closing(byte) {
                delimiters.push(end);
            } else if delimiters.last() == Some(&byte) {
                delimiters.pop();
                if delimiters.is_empty() {
                    let rest = &syntax[found.end() + relative + 1..];
                    if re!(r"^\s*\.\s*unwrap_or_default\s*\(\s*\)").is_match(rest) {
                        return true;
                    }
                    break;
                }
            }
        }
    }
    false
}

fn filter_discards_errors(syntax: &str, first_line_len: usize) -> bool {
    let filter = re!(r"\.\s*filter_map\s*\(");
    let error_to_none = re!(r"\.\s*ok\s*\(\s*\)|\bResult\s*::\s*ok\b");
    for found in filter
        .find_iter(syntax)
        .take_while(|found| found.start() < first_line_len)
    {
        let mut delimiters = vec![b')'];
        for (relative, byte) in syntax.as_bytes()[found.end()..].iter().copied().enumerate() {
            if let Some(end) = closing(byte) {
                delimiters.push(end);
            } else if delimiters.last() == Some(&byte) {
                delimiters.pop();
                if delimiters.is_empty() {
                    if error_to_none.is_match(&syntax[found.end()..found.end() + relative]) {
                        return true;
                    }
                    break;
                }
            }
        }
    }
    false
}

fn orphan_task_spawn(syntax: &str, first_line_len: usize) -> bool {
    let spawn = re!(
        r"^\s*(?:let\s+_\s*=\s*)?(?:(?:tokio|std\s*::\s*thread)\s*::\s*(?:task\s*::\s*)?)?spawn\s*\("
    );
    for found in spawn
        .find_iter(syntax)
        .take_while(|found| found.start() < first_line_len)
    {
        let mut delimiters = vec![b')'];
        let after_open = found.end();
        for (relative, byte) in syntax.as_bytes()[after_open..].iter().copied().enumerate() {
            if let Some(end) = closing(byte) {
                delimiters.push(end);
            } else if delimiters.last() == Some(&byte) {
                delimiters.pop();
                if delimiters.is_empty() {
                    let rest = syntax[after_open + relative + 1..].trim_start();
                    if rest.starts_with(';') {
                        return true;
                    }
                    break;
                }
            }
        }
    }
    false
}

fn unbounded_network_allocation(window: &[&str]) -> Option<String> {
    let parse_len = re!(r"\blet\s+(?:mut\s+)?([a-zA-Z_]\w*)\s*=\s*[^;\n]*from_(?:be|le)_bytes\b");
    let line = window.first()?;
    let captures = parse_len.captures(line)?;
    let var_name = captures[1].to_owned();

    let allocation = re!(
        r"\b(?:vec!\s*\[[^;\]]*;\s*([A-Za-z_]\w*)\s*\]|Vec\s*::\s*with_capacity\s*\(\s*([A-Za-z_]\w*)\s*\))"
    );
    let ensure = re!(
        r"^\s*ensure_frame_size\s*\(\s*([A-Za-z_]\w*)\s*,\s*(?:[A-Za-z_]\w*|\d+)\s*\)\s*\?\s*;"
    );
    let upper = re!(r"^\s*if\s+([A-Za-z_]\w*)\s*>\s*(?:MAX_[A-Za-z_0-9]+|\d+)\s*\{\s*$");
    let inline_upper = re!(
        r"^\s*if\s+([A-Za-z_]\w*)\s*>\s*(?:MAX_[A-Za-z_0-9]+|\d+)\s*\{\s*return\s+Err\s*\([^;]*\)\s*;\s*\}\s*$"
    );
    let reject = re!(r"^\s*return\s+Err\s*\([^;]*\)\s*;\s*$");
    for (index, following) in window.iter().enumerate().skip(1).take(8) {
        if ensure.captures(following).is_some_and(|c| c[1] == var_name)
            || inline_upper
                .captures(following)
                .is_some_and(|c| c[1] == var_name)
            || (upper.captures(following).is_some_and(|c| c[1] == var_name)
                && window
                    .get(index + 1)
                    .is_some_and(|line| reject.is_match(line))
                && window.get(index + 2).is_some_and(|line| line.trim() == "}"))
        {
            return None;
        }
        if allocation.captures_iter(following).any(|c| {
            c.get(1)
                .or_else(|| c.get(2))
                .is_some_and(|name| name.as_str() == var_name)
        }) {
            return Some(var_name);
        }
        // Do not associate the parsed length with a later function or binding.
        if following.trim_start().starts_with('}')
            || re!(r"^\s*let\s+(?:mut\s+)?([A-Za-z_]\w*)\b")
                .captures(following)
                .is_some_and(|c| c[1] == var_name)
        {
            break;
        }
    }
    None
}

fn reactive_boundaries(syntax: &str) -> Vec<usize> {
    let tokens = re!(
        r"(?P<reactive>\b(?:create_effect|create_memo|create_resource|create_local_resource|Effect::new|Memo::new|Resource::new|LocalResource::new)\s*\(|\bview!\s*[{(\[])|[(){}\[\]]"
    );
    let mut closings = Vec::new();
    let mut reactive_depth = None;
    let mut boundaries = Vec::new();
    for captures in tokens.captures_iter(syntax) {
        // INVARIANT: captures_iter match guarantees group 0 is present.
        let token = captures.get(0).expect("token exists");
        let delimiter = token.as_str().as_bytes()[token.len() - 1];
        if let Some(end) = closing(delimiter) {
            closings.push(end);
            if captures.name("reactive").is_some() && reactive_depth.is_none() {
                reactive_depth = Some(closings.len());
                boundaries.push(token.end());
            }
        } else if closings.last() == Some(&delimiter) {
            if reactive_depth == Some(closings.len()) {
                boundaries.push(token.start());
                reactive_depth = None;
            }
            closings.pop();
        }
    }
    boundaries
}

#[derive(Default)]
struct TransactionScope {
    depth: usize,
    transaction: bool,
    publications: Vec<usize>,
}

fn transactional_publications(syntax: &str) -> Vec<usize> {
    if !syntax.contains("publish") {
        return Vec::new();
    }
    let tokens = re!(
        r"(?P<function>\bfn\s+(?:r#)?[A-Za-z_]\w*)|(?P<transaction>\bDatabaseTransaction\b|\.\s*begin(?:_with_config)?\s*\()|(?P<publish>\b(?:event_bus|event_publisher)\s*\.\s*publish\s*\()|[(){}\[\];]"
    );
    let mut pending: Option<TransactionScope> = None;
    let mut functions: Vec<TransactionScope> = Vec::new();
    let mut closings = Vec::new();
    let mut publications = Vec::new();
    for captures in tokens.captures_iter(syntax) {
        // INVARIANT: captures_iter match guarantees group 0 is present.
        let token = captures.get(0).expect("token exists");
        let delimiter = token.as_str().as_bytes()[token.len() - 1];
        if captures.name("function").is_some() {
            pending = Some(TransactionScope {
                depth: closings.len(),
                ..Default::default()
            });
            continue;
        }
        if captures.name("transaction").is_some()
            && let Some(scope) = pending.as_mut().or_else(|| functions.last_mut())
        {
            scope.transaction = true;
        }
        if captures.name("publish").is_some()
            && pending.is_none()
            && let Some(scope) = functions.last_mut()
        {
            scope.publications.push(token.start());
        }
        if let Some(end) = closing(delimiter) {
            if delimiter == b'{'
                && pending
                    .as_ref()
                    .is_some_and(|scope| scope.depth == closings.len())
            {
                // INVARIANT: pending is verified Some in the condition above.
                functions.push(pending.take().expect("pending scope exists"));
            }
            closings.push(end);
        } else if closings.pop_if(|closing| *closing == delimiter).is_some() {
            if let Some(scope) = functions.pop_if(|scope| scope.depth == closings.len())
                && scope.transaction
            {
                publications.extend(scope.publications);
            }
        } else if delimiter == b';'
            && pending
                .as_ref()
                .is_some_and(|scope| scope.depth == closings.len())
        {
            pending = None;
        }
    }
    publications.sort_unstable();
    publications
}

fn matched_with_literals<'a>(
    regex: &Regex,
    code: &'a str,
    syntax: &str,
) -> Option<regex::Captures<'a>> {
    regex.captures_iter(code).find(|capture| {
        capture.get(0).is_some_and(|matched| {
            syntax
                .as_bytes()
                .get(matched.start())
                .is_some_and(|byte| !byte.is_ascii_whitespace())
        })
    })
}

// Keep already normalized owned keys instead of duplicating their text.
fn normalize_dependency_key(key: String) -> String {
    if key.contains('-') {
        key.replace('-', "_")
    } else {
        key
    }
}

/// Parse a `Cargo.toml` manifest and return normalized crate identifiers declared
/// exclusively in `[dev-dependencies]` (or `[target.*.dev-dependencies]`), not in `[dependencies]`.
pub fn parse_dev_only_crates(manifest: &str) -> Result<BTreeSet<String>, toml::de::Error> {
    #[derive(serde::Deserialize)]
    struct Dependencies {
        #[serde(default)]
        dependencies: BTreeMap<String, serde::de::IgnoredAny>,
        #[serde(default, rename = "dev-dependencies")]
        dev_dependencies: BTreeMap<String, serde::de::IgnoredAny>,
    }

    #[derive(serde::Deserialize)]
    struct Manifest {
        #[serde(flatten)]
        package: Dependencies,
        #[serde(default)]
        target: BTreeMap<String, Dependencies>,
    }

    let mut manifest: Manifest = toml::from_str(manifest)?;
    let mut development = BTreeSet::new();
    for table in std::iter::once(&mut manifest.package).chain(manifest.target.values_mut()) {
        // Cargo exposes a renamed dependency under its local key.
        for key in std::mem::take(&mut table.dev_dependencies).into_keys() {
            development.insert(normalize_dependency_key(key));
        }
    }
    // All development names are known. Remove normal names directly
    // rather than retaining a second normalized dependency set.
    if development.is_empty() {
        return Ok(development);
    }
    for table in std::iter::once(manifest.package).chain(manifest.target.into_values()) {
        for key in table.dependencies.into_keys() {
            development.remove(&normalize_dependency_key(key));
            if development.is_empty() {
                return Ok(development);
            }
        }
    }
    Ok(development)
}

#[cfg(test)]
mod manifest_tests {
    use super::*;

    #[test]
    fn normal_dependencies_remove_dev_names_across_all_target_tables() {
        let manifest = r#"
[dependencies]
root_shared = "1"

[dev-dependencies]
target-shared = "1"
keep-me = "1"
alias = { package = "upstream", version = "1" }

[target.'cfg(unix)'.dependencies]
another-shared = "1"

[target.'cfg(unix)'.dev-dependencies]
root-shared = "1"
keep_me = "1"

[target.'cfg(windows)'.dependencies]
target_shared = "1"
upstream = "1"

[target.'cfg(windows)'.dev-dependencies]
another_shared = "1"
"#;
        assert_eq!(
            parse_dev_only_crates(manifest).unwrap(),
            BTreeSet::from(["alias".to_owned(), "keep_me".to_owned()])
        );
        let normal_only = "[dependencies]\nnormal = '1'\n";
        assert!(parse_dev_only_crates(normal_only).unwrap().is_empty());
        let all_shared = "[dependencies]\nshared = '1'\n[dev-dependencies]\nshared = '1'\n";
        assert!(parse_dev_only_crates(all_shared).unwrap().is_empty());
    }
}

/// Scan one Rust source with a caller-supplied path, which controls context exemptions.
pub fn scan_source(path: &Path, content: &str) -> Vec<Finding> {
    scan_crate_source(path, content, &BTreeSet::new())
}

/// Scan one Rust source with crate-level `[dev-dependencies]` awareness.
pub fn scan_crate_source(
    path: &Path,
    content: &str,
    dev_only_crates: &BTreeSet<String>,
) -> Vec<Finding> {
    scan_crate_source_with_status(path, content, dev_only_crates).0
}

/// Keep the public finding-only API while exposing incomplete AST coverage to the CLI.
pub(crate) fn scan_crate_source_with_status(
    path: &Path,
    content: &str,
    dev_only_crates: &BTreeSet<String>,
) -> (Vec<Finding>, Option<ScanFailure>) {
    // Empty until each rule has explicit recorded corpus and runtime approval.
    // No CLI/environment switch can bypass that policy.
    const APPROVED_DATAFLOW_RULES: &[&str] = &[];
    scan_with_approved_dataflow(path, content, dev_only_crates, APPROVED_DATAFLOW_RULES)
}

fn scan_with_approved_dataflow(
    path: &Path,
    content: &str,
    dev_only_crates: &BTreeSet<String>,
    approved: &[&str],
) -> (Vec<Finding>, Option<ScanFailure>) {
    if approved.is_empty() {
        return scan_crate_source_observed(
            path,
            content,
            dev_only_crates,
            false,
            |_, _, _, _| {},
            |_, _, _, _| {},
        );
    }
    parity_preview::scan_with_approval(path, content, dev_only_crates, approved)
}

// Observe the existing eligibility and occurrences in the same legacy pass.
// The default path does not collect AST occurrence records or build the byte-position map.
fn scan_crate_source_observed(
    path: &Path,
    content: &str,
    dev_only_crates: &BTreeSet<String>,
    map_ast_evidence: bool,
    mut observe_line: impl FnMut(usize, bool, bool, bool),
    mut observe_occurrence: impl FnMut(
        usize,
        &'static str,
        Option<usize>,
        Option<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    ),
) -> (Vec<Finding>, Option<ScanFailure>) {
    if let Some(reason) = source::rust_input_limit(content) {
        return (Vec::new(), Some(ScanFailure::Incomplete(reason)));
    }
    let file = source::report_path(path);
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase();
    let parts: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let views = source::lex(content);
    let parsed = views.parse_rust();
    let ast_error = parsed
        .as_ref()
        .err()
        .map(|error| ScanFailure::Incomplete(error.to_string()));
    let parsed = parsed.ok();
    let file_test_attribute = parsed
        .as_ref()
        .is_some_and(|file| ast::is_test_item(&file.attrs));
    let test_file = file_test_attribute
        || parts.iter().any(|part| {
            matches!(
                part.as_str(),
                "tests"
                    | "benches"
                    | "rustok-test-utils"
                    | "test_helpers"
                    | "test_support"
                    | "testing"
                    | "fixtures"
                    | "mocks"
            ) || part.ends_with("_tests")
                || part.ends_with("_test")
        })
        || [
            "_test.rs",
            "_tests.rs",
            "_test_support.rs",
            "mock.rs",
            "stub.rs",
            "_evidence.rs",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || matches!(name.as_str(), "test.rs" | "tests.rs" | "test_support.rs");
    let cli_file = name == "main.rs"
        || name == "cli.rs"
        || parts
            .iter()
            .any(|part| matches!(part.as_str(), "cli" | "bin" | "xtask" | "rustok-doctor"));
    let lines = views.lines();
    let mut scan = Scan {
        file,
        lines: &lines,
        code: views.code.as_str(),
        syntax: views.syntax.as_str(),
        findings: Vec::new(),
        remaining_finding_bytes: MAX_NATIVE_FINDING_BYTES,
        finding_limit_line: None,
        test_file,
        build_file: name == "build.rs" || parts.iter().any(|part| part == "examples"),
        migration: name.starts_with("m202") || parts.iter().any(|part| part.contains("migration")),
        vendored: parts.iter().any(|part| part.contains("vendored")),
        services: parts
            .iter()
            .any(|part| part == "services" || part == "service")
            || matches!(name.as_str(), "service.rs" | "services.rs")
            || name.ends_with("_service.rs"),
        error_file: name.contains("error"),
        cli_file,
    };
    let syntax = views.syntax.as_str();
    // Most files never reach the discarded-signal check. Walk delimiters
    // only on demand and share the index across findings in this file.
    let reactive = OnceCell::new();
    let publications = if parsed.is_none() || scan.vendored || scan.build_file {
        transactional_publications(syntax)
    } else {
        Vec::new()
    };
    let has_unprepared_sql = syntax.contains("execute_unprepared");
    let has_bounded_facts = re!(r"\b\w+_(?:present|length|len|non_nil|kind)\s*=").is_match(syntax)
        || re!(r"(?s)\btracing\s*::\s*(?:trace|debug|info|warn|error)!\s*\([^;]*\b\w+_(?:present|length|len|non_nil|kind)\b")
            .is_match(syntax);
    let has_include = syntax.contains("include");
    let code = if scan.migration || has_include {
        views.code.as_str()
    } else {
        ""
    };
    // Match the invocation in the syntax view, then parse the original literal
    // from the code view at the same byte offsets. Literal contents cannot
    // introduce fake invocations or closing delimiters.
    let mut includes = BTreeMap::new();
    if has_include {
        let invocations = re!(r"(?x)
            (?P<qualifier>
                (?::: \s*)? (?: \b (?:r\#)? (?:_|\p{XID_Start}) \p{XID_Continue}* \s* :: \s* )+
                | :: \s*
            )?
            (?P<invocation>\b (?:r\#)? include \s* ! \s*
                (?: \(\s*,?\s*\) | \[\s*,?\s*\] | \{\s*,?\s*\} )
            )");
        includes.extend(invocations.captures_iter(syntax).filter_map(|capture| {
            if let Some(qualifier) = capture.name("qualifier") {
                let path = qualifier.as_str().trim_end().strip_suffix("::")?.trim();
                let path = path.strip_prefix("::").unwrap_or(path).trim_start();
                // A different explicitly named namespace does not identify the
                // builtin; it may export an unrelated macro called include.
                if !matches!(path, "std" | "core" | "r#std" | "r#core") {
                    return None;
                }
            }
            let matched = capture.name("invocation")?;
            let invocation = code.get(matched.range())?;
            let (_, arguments) = invocation.split_once('!')?;
            let arguments = arguments.trim();
            let argument = arguments.get(1..arguments.len().checked_sub(1)?)?.trim();
            let argument = argument.strip_suffix(',').unwrap_or(argument).trim_end();
            let literal = syn::parse_str::<syn::LitStr>(argument).ok()?;
            if !literal.suffix().is_empty() {
                return None;
            }
            let included = literal.value();
            included
                .ends_with(".rs")
                .then_some((matched.start(), (invocation, included)))
        }));
    }
    let trigger_candidates = if scan.migration {
        sql::column_update_triggers(code, syntax)
    } else {
        Vec::new()
    };
    let mut has_shadow_shim = false;
    let mut offset = 0;
    let mut depth = 0usize;
    let dev_imports = if !dev_only_crates.is_empty()
        && !scan.test_file
        && !scan.build_file
        && !scan.vendored
        && syntax.contains("use")
    {
        parsed
            .as_ref()
            .map(|file| ast::DevImports::from_file(content, file, dev_only_crates))
            .unwrap_or_default()
    } else {
        ast::DevImports::default()
    };
    let lexical = parsed
        .as_ref()
        .map(|file| ast::LexicalContext::from_file(content, file));
    let transport_guards = if !scan.test_file
        && !scan.build_file
        && !scan.vendored
        && content.contains("tenant_id")
        && (content.contains("AuthContext") || content.contains("RequestContext"))
    {
        parsed
            .as_ref()
            .map(ast::tenant_transport_guard::lines)
            .unwrap_or_default()
    } else {
        BTreeSet::new()
    };
    let mut test_scopes = Vec::new();
    let mut pending_test = false;
    let mut loop_depths = Vec::new();
    let mut pending_loop = false;
    let mut static_depth = None;
    let mut pending_static = false;
    let mut static_delimiters = Vec::new();
    let mut async_depth = None;
    let mut pending_async = false;
    let mut in_fn_params = false;
    let mut fn_param_parens = 0usize;
    let mut guards: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut sql_bindings = BTreeMap::new();

    for (index, line) in lines.iter().enumerate() {
        if let Some(failure) = scan.finding_failure() {
            return (Vec::new(), Some(failure));
        }
        let line_number = index + 1;
        let syntax_line = line.syntax;
        let comment = line.comment;
        let code_part = syntax_line.trim();
        let line_start = offset;
        let statement_offset = line_start + syntax_line.len() - syntax_line.trim_start().len();
        offset += syntax_line.len() + 1;

        let in_test_item = lexical
            .as_ref()
            .is_some_and(|context| context.in_test_item(line_number));
        let test_attribute = lexical.as_ref().map_or_else(
            || {
                re!(r"#\s*\[\s*(?:cfg\s*\(\s*test\s*\)|(?:tokio::)?test(?:\s*\([^]]*\))?)\s*\]")
                    .is_match(code_part)
                    || re!(r"\bmod\s+tests?\b").is_match(code_part)
            },
            |context| context.finishes_test_attribute(line_number),
        );
        let test_context = scan.test_file
            || in_test_item
            || !test_scopes.is_empty()
            || pending_test
            || test_attribute;
        if !test_context && !scan.build_file && has_offset(&trigger_candidates, line_start, offset)
        {
            scan.add(line_number, TRIGGER_ROW_CHANGE, "Column-Filtered Update Trigger", Severity::High,
                "Column-filtered AFTER UPDATE trigger may miss changes made by a BEFORE trigger. Check the active migration chain and database semantics.",
                "If another trigger derives a watched column, observe row changes with the owner-approved trigger predicate.");
        }

        if scan.migration
            && !scan.cli_file
            && !test_context
            && re!(r"\b(?:unreachable|panic)!\s*\(").is_match(code_part)
        {
            scan.add(
                line_number,
                MIGRATION_PANIC,
                "Panicking Migration Failure Path",
                Severity::High,
                "Calling unreachable!(...) or panic!(...) inside database migration. Migrations must return typed DbErr::Custom on unsupported dialects.",
                "Replace with return Err(DbErr::Custom(\"unsupported database backend\".to_string())).",
            );
        }

        if !test_context && !scan.build_file && !scan.vendored {
            let marker = re!(r"\b(?:todo|unimplemented)\s*!\s*[(\[{]")
                .find(code_part)
                .or_else(|| {
                    re!(r"(?i)\b(?:FIXME|TODO|XXX)\b|in production you'd|not production(?: ready)?|dummy implementation|stub for now").find(comment)
                });
            if let Some(marker) = marker {
                scan.add(
                    line_number,
                    UNFINISHED_CODE,
                    "Lingering Incomplete Marker",
                    Severity::Medium,
                    format!(
                        "Found unfinished work marker '{}'. Check the reachable behavior.",
                        marker.as_str()
                    ),
                    "Implement required behavior and track agreed follow-up in the owner plan.",
                );
            }
            if !scan.migration
                && re!(r"(?i)^//\s*(?:create a new|initialize the|return the result|helper function to|function to get|construct a new)\b")
                    .is_match(comment.trim())
            {
                scan.add(
                    line_number,
                    SLOP_COMMENT,
                    "Captain-Obvious Redundant Comment",
                    Severity::Medium,
                    "Comment mechanically restates the adjacent code without explaining domain invariants or rationale.",
                    "Remove the redundant comment or explain the non-obvious invariant.",
                );
            }
        }
        if code_part.is_empty() {
            continue;
        }
        let opens = code_part.bytes().filter(|byte| *byte == b'{').count();
        let closes = code_part.bytes().filter(|byte| *byte == b'}').count();
        if test_attribute {
            pending_test = true;
        }
        observe_line(
            line_number,
            sql_scope_eligible(has_unprepared_sql, test_context, scan.migration),
            !test_context && !scan.build_file,
            !scan.test_file && !scan.build_file && !scan.vendored,
        );
        if pending_test {
            if opens > 0 {
                test_scopes.push(depth);
                pending_test = false;
            } else if code_part.contains(';') {
                pending_test = false;
            }
        }
        if re!(r"\b(?:for\s+[^;{]+?\s+in\b|while\b)").is_match(code_part) {
            if opens > 0 {
                loop_depths.push(depth);
            } else {
                pending_loop = true;
            }
        } else if pending_loop && opens > 0 {
            loop_depths.push(depth);
            pending_loop = false;
        }
        let static_decl = re!(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:static|const)\b")
            .is_match(code_part)
            || code_part.contains("Lazy::new")
            || code_part.contains("LazyLock::new")
            || code_part.contains("lazy_static!");
        if static_decl || pending_static {
            if !pending_static {
                static_delimiters.clear();
            }
            let mut terminated = false;
            for byte in code_part.bytes() {
                match byte {
                    b'(' | b'[' => static_delimiters.push(byte),
                    b')' if static_delimiters.last() == Some(&b'(') => {
                        static_delimiters.pop();
                    }
                    b']' if static_delimiters.last() == Some(&b'[') => {
                        static_delimiters.pop();
                    }
                    b';' if static_delimiters.is_empty() => {
                        terminated = true;
                        break;
                    }
                    _ => {}
                }
            }
            if opens > 0 {
                static_depth = Some(depth);
                pending_static = false;
            } else {
                pending_static = !terminated;
            }
        }

        if let Some(captures) =
            re!(r"\b(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-zA-Z_]\w*)")
                .captures(code_part)
        {
            let fn_name = &captures[1];
            if fn_name != "from"
                && !fn_name.starts_with("from_")
                && let Some(paren_pos) = code_part.find('(')
            {
                let after_paren = &code_part[paren_pos..];
                let open_p = after_paren.bytes().filter(|b| *b == b'(').count();
                let close_p = after_paren.bytes().filter(|b| *b == b')').count();
                if open_p > close_p {
                    in_fn_params = true;
                    fn_param_parens = open_p - close_p;
                }
                if !test_context && !scan.test_file && !scan.build_file {
                    let ptr_arg = re!(
                        r":\s*(?:Option\s*<\s*)?&(?:String|Vec\s*<|PathBuf)\b|&\[\s*&String\s*\]"
                    );
                    if ptr_arg.is_match(after_paren) {
                        scan.add(line_number, PTR_ARG, "Overly Restrictive Pointer Argument", Severity::High,
                            "Function takes an immutable reference to an owned container ('&String', '&Vec', or '&PathBuf') instead of a borrowed slice ('&str', '&[T]', or '&Path').",
                            "Change parameter to a borrowed slice ('&str', '&[T]', or '&Path') to accept both borrowed and owned callers without unnecessary allocations.");
                    }
                }
            }
        } else if in_fn_params {
            let open_p = code_part.bytes().filter(|b| *b == b'(').count();
            let close_p = code_part.bytes().filter(|b| *b == b')').count();
            if !test_context && !scan.test_file && !scan.build_file {
                let ptr_arg =
                    re!(r":\s*(?:Option\s*<\s*)?&(?:String|Vec\s*<|PathBuf)\b|&\[\s*&String\s*\]");
                if ptr_arg.is_match(code_part) {
                    scan.add(line_number, PTR_ARG, "Overly Restrictive Pointer Argument", Severity::High,
                        "Function takes an immutable reference to an owned container ('&String', '&Vec', or '&PathBuf') instead of a borrowed slice ('&str', '&[T]', or '&Path').",
                        "Change parameter to a borrowed slice ('&str', '&[T]', or '&Path') to accept both borrowed and owned callers without unnecessary allocations.");
                }
            }
            if fn_param_parens + open_p <= close_p {
                in_fn_params = false;
                fn_param_parens = 0;
            } else {
                fn_param_parens = (fn_param_parens + open_p) - close_p;
            }
        }

        if let Some(captures) =
            re!(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?async\s+fn\s+([a-zA-Z_]\w*)").captures(code_part)
        {
            let function = &captures[1];
            if opens > 0 {
                async_depth = Some(depth);
            } else {
                pending_async = true;
            }
            if scan.services
                && !test_context
                && code_part.starts_with("pub")
                && re!(
                    r"^(?:create|update|delete|set|reconcile|merge|publish|execute|handle|dispatch)"
                )
                .is_match(function)
                && !scan.lines[index.saturating_sub(15)..index]
                    .iter()
                    .any(|previous| previous.syntax.contains("instrument"))
            {
                scan.add(line_number, STRUCTURED_TRACE, "Contextual Trace Spans", Severity::Medium,
                    format!("Candidate mutation '{function}' has no nearby instrumentation marker."),
                    "Verify that the owner entry point has the required operation and tenant context.");
            }
        } else if pending_async && opens > 0 {
            async_depth = Some(depth);
            pending_async = false;
        }
        if async_depth.is_some() && !test_context {
            if (parsed.is_none() || scan.vendored || scan.build_file)
                && re!(r"\bstd::thread::sleep\s*\(").is_match(code_part)
            {
                scan.add(
                    line_number,
                    SYNC_SLEEP_AWAIT,
                    "Sync Sleep in Async Code",
                    Severity::Critical,
                    "Blocking sleep appears in an async function. Verify which thread executes it.",
                    "Use tokio::time::sleep(duration).await on executor workers.",
                );
            }
            let blocking_fs = re!(
                r"\bstd::fs::(?:read|read_to_string|write|remove_file|remove_dir|remove_dir_all|create_dir|create_dir_all|copy|rename|File::open|File::create)\s*\("
            );
            if (parsed.is_none() || scan.vendored || scan.build_file)
                && blocking_fs.is_match(code_part)
            {
                scan.add(
                    line_number,
                    BLOCKING_IO_IN_ASYNC,
                    "Blocking I/O in Async Code",
                    Severity::High,
                    "Synchronous std::fs I/O appears in an async function. This blocks the Tokio executor worker thread.",
                    "Use tokio::fs or execute blocking filesystem operations inside tokio::task::spawn_blocking.",
                );
            }
            if (parsed.is_none() || scan.vendored || scan.build_file)
                && re!(r"\bstd::process::Command::new\s*\(").is_match(code_part)
            {
                scan.add(
                    line_number,
                    BLOCKING_IO_IN_ASYNC,
                    "Blocking Process Execution in Async Code",
                    Severity::High,
                    "Synchronous std::process::Command appears in an async function. This blocks the Tokio executor worker thread.",
                    "Use tokio::process::Command or execute inside tokio::task::spawn_blocking.",
                );
            }
            if let Some(captures) = re!(
                r"\blet\s+(?:mut\s+)?([a-zA-Z_]\w*)\s*=\s*([^;\n]+?\.(?:lock|read|write)\s*\(\s*\))"
            )
            .captures(code_part)
            {
                let acquisition = scan.lines[index..(index + 6).min(scan.lines.len())]
                    .iter()
                    .map(|line| line.syntax.trim())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !code_part.contains("tokio::sync")
                    && !acquisition
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .contains(".await")
                {
                    guards.insert(captures[1].to_owned(), (line_number, depth));
                }
            }
            if let Some(captures) =
                re!(r"^(?:(?:std|core)::mem::)?drop\s*\(\s*([A-Za-z_]\w*)\s*\)\s*;")
                    .captures(code_part)
                && guards
                    .get(&captures[1])
                    .is_some_and(|guard| guard.1 == depth)
            {
                guards.remove(&captures[1]);
            }
            if re!(r"\.await\b").is_match(code_part) {
                let active: Vec<_> = guards
                    .iter()
                    .filter(|(_, guard)| depth >= guard.1)
                    .map(|(name, guard)| (name.clone(), *guard))
                    .collect();
                for (name, (acquired, _)) in active {
                    scan.add(line_number, SYNC_LOCK_AWAIT, "Sync Lock Held Across Await", Severity::Critical,
                        format!("Possible synchronous guard '{name}' from line {acquired} across .await."),
                        format!("Verify the guard type and end '{name}' scope before awaiting when possible."));
                    guards.remove(&name);
                }
            }
        }

        check_rules(
            &mut scan,
            RuleContext {
                index,
                test_context,
                loop_depth: loop_depths.last().copied(),
                static_depth,
                async_depth,
                depth,
                statement_offset,
                lexical: lexical.as_ref(),
                transport_guard: transport_guards.contains(&line_number),
                reactive: &reactive,
                publication: has_offset(&publications, line_start, offset),
                includes: &includes,
                has_shadow_shim,
                has_unprepared_sql,
                has_bounded_facts,
                dev_only_crates,
                dev_imports: &dev_imports,
            },
            &mut sql_bindings,
            &mut observe_occurrence,
        );

        has_shadow_shim |= !test_context
            && re!(r"\b(?:mod\s+\w+_shim\b|macro_rules\s*!\s*(?:format|println)\b)")
                .is_match(code_part);

        depth = depth.saturating_add(opens).saturating_sub(closes);
        guards.retain(|_, guard| guard.1 <= depth);
        sql_bindings.retain(|binding_depth, _| *binding_depth <= depth);
        while test_scopes.last().is_some_and(|scope| depth <= *scope) {
            test_scopes.pop();
        }
        while loop_depths.last().is_some_and(|scope| depth <= *scope) {
            loop_depths.pop();
        }
        if async_depth.is_some_and(|scope| depth <= scope) {
            async_depth = None;
            guards.clear();
        }
        if static_depth.is_some_and(|scope| depth <= scope) {
            static_depth = None;
        }
    }
    if let Some(failure) = scan.finding_failure() {
        return (Vec::new(), Some(failure));
    }
    if !scan.vendored
        && let Some(parsed) = parsed
    {
        let (mut ast_findings, ast_occurrences) = ast::scan_observed(
            path,
            &parsed,
            &lines,
            scan.test_file,
            !scan.test_file && !scan.build_file,
            !scan.test_file
                && scan.build_file
                && name == "build.rs"
                && !parts.iter().any(|part| part == "examples"),
            !scan.migration,
            map_ast_evidence,
        );
        if !scan.test_file
            && !scan.build_file
            && path.ends_with(Path::new("apps/server/src/services/rbac_service.rs"))
        {
            ast_findings.extend(ast::rbac_scope::scan(&parsed));
        } else if !scan.test_file
            && !scan.build_file
            && path.ends_with(Path::new("apps/server/src/middleware/tenant.rs"))
        {
            ast_findings.extend(ast::tenant_cache::scan(&parsed));
        } else if !scan.test_file
            && !scan.build_file
            && path.ends_with(Path::new("apps/server/src/middleware/channel.rs"))
        {
            ast_findings.extend(ast::channel_auth::scan(&parsed));
        }
        if !scan.test_file && !scan.build_file {
            ast_findings.extend(ast::secret_debug::scan(path, &parsed));
            ast_findings.extend(ast::security_gate::scan(path, &parsed, content));
            ast_findings.extend(ast::url_owner::scan(path, &parsed));
            ast_findings.extend(ast::http_body_owner::scan(path, &parsed));
            ast_findings.extend(ast::permit_owner::scan(path, &parsed));
            ast_findings.extend(ast::mounted_secret::scan_startup(path, &parsed));
            ast_findings.extend(ast::mounted_secret::scan_manifest_files(path, &parsed));
            if path.ends_with(Path::new("crates/modules/rustok-auth/src/credentials.rs")) {
                ast_findings.extend(ast::auth_crypto::scan(&parsed));
            } else if path.ends_with(Path::new("crates/utils/rustok-secrets/src/lib.rs")) {
                ast_findings.extend(ast::mounted_secret::scan(&parsed));
            } else if path.ends_with(Path::new("crates/utils/rustok-secrets/src/remote.rs")) {
                ast_findings.extend(ast::mounted_secret::scan_remote(&parsed));
            } else if path.ends_with(Path::new(
                "crates/modules/rustok-modules/src/capability_http.rs",
            )) {
                ast_findings.extend(ast::artifact_http::scan(&parsed));
            }
        }
        let map = map_ast_evidence
            .then(|| crate::dataflow::SourceMap::new(content, &parsed))
            .flatten();
        for (line, rule, spans) in ast_occurrences {
            let anchor =
                spans.and_then(|(span, _, _)| map.as_ref()?.range(span).map(|range| range.start));
            let evidence = spans.and_then(|(_, source, sink)| {
                let map = map.as_ref()?;
                Some((map.range(source)?, map.range(sink)?))
            });
            observe_occurrence(line, rule, anchor, evidence);
        }
        for finding in ast_findings {
            if finding.line == 0 || finding.line > scan.lines.len() {
                continue;
            }
            let content = scan.lines[finding.line - 1].code.trim();
            if let Err(failure) = scan.reserve_finding(
                finding.line,
                content,
                &finding.message,
                &finding.suggested_fix,
            ) {
                return (Vec::new(), Some(failure));
            }
            scan.findings.push(Finding {
                pattern_id: finding.pattern_id.id(),
                rule_name: finding.rule_name,
                severity: finding.severity,
                confidence: Confidence::Heuristic,
                file: scan.file.clone(),
                line: finding.line,
                content: content.to_owned(),
                message: finding.message,
                suggested_fix: Some(finding.suggested_fix),
                evidence: Evidence::Ast,
            });
        }
    }
    (scan.findings, if scan.vendored { None } else { ast_error })
}

// Both offset lists are ordered by the source position.
fn has_offset(positions: &[usize], start: usize, end: usize) -> bool {
    positions
        .get(positions.partition_point(|position| *position < start))
        .is_some_and(|position| *position < end)
}

struct RuleContext<'a> {
    index: usize,
    test_context: bool,
    loop_depth: Option<usize>,
    static_depth: Option<usize>,
    async_depth: Option<usize>,
    depth: usize,
    statement_offset: usize,
    lexical: Option<&'a ast::LexicalContext<'a>>,
    transport_guard: bool,
    reactive: &'a OnceCell<Vec<usize>>,
    publication: bool,
    includes: &'a BTreeMap<usize, (&'a str, String)>,
    has_shadow_shim: bool,
    has_unprepared_sql: bool,
    has_bounded_facts: bool,
    dev_only_crates: &'a BTreeSet<String>,
    dev_imports: &'a ast::DevImports<'a>,
}

fn sql_scope_eligible(has_unprepared_sql: bool, test_context: bool, migration: bool) -> bool {
    has_unprepared_sql && !test_context && !migration
}

fn check_rules(
    scan: &mut Scan<'_>,
    context: RuleContext<'_>,
    sql_bindings: &mut BTreeMap<usize, BTreeMap<String, sql::FormatOrigin>>,
    observe_occurrence: &mut impl FnMut(
        usize,
        &'static str,
        Option<usize>,
        Option<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    ),
) {
    let RuleContext {
        index,
        test_context,
        loop_depth,
        static_depth,
        async_depth,
        depth,
        statement_offset,
        lexical,
        transport_guard,
        reactive,
        publication,
        includes,
        has_shadow_shim,
        has_unprepared_sql,
        has_bounded_facts,
        dev_only_crates,
        dev_imports,
    } = context;
    let number = index + 1;
    let lines = scan.lines;
    let code = lines[index].code;
    let syntax = lines[index].syntax;
    let text = syntax.trim();

    if !test_context && !scan.build_file {
        let start = lines[index].start;
        let end = start + lines[index].syntax.len() + 1;
        for (_, (matched, included)) in includes.range(start..end) {
            if scan.finding_limit_line.is_some() {
                return;
            }
            let suggestion = Path::new(included)
                .file_stem()
                .and_then(|value| value.to_str())
                .filter(|module| syn::parse_str::<syn::Ident>(module).is_ok())
                .map_or_else(
                    || "Use a valid Rust module identifier and an explicit module path; expose only the required items.".to_owned(),
                    |module| format!("Declare mod {module}; and expose only the required items."),
                );
            scan.add(number, ZERO_INCLUDE, "Zero Include Slop", Severity::High,
                format!("Forbidden file-stitching macro '{}'. Use canonical 'mod ...;' and public exports.", matched),
                suggestion);

            if has_shadow_shim {
                scan.add(number, SHADOW_MACRO_HIJACK, "Shadow Macro & Module Include Hijack", Severity::High,
                    format!("Possible ambient module or macro shadowing before include!('{}'). Verify whether the included source resolves through the local definition.", included),
                    "Verify name resolution and use explicit typed interfaces where ambient scope changes behavior.");
            }
        }
    }

    if !test_context {
        if re!(r"^\s*(?:[A-Za-z_]\w*\s*\.\s*)?(?:transaction|txn|tx)\b").is_match(text) {
            let continuation_of_discarded = scan.lines[..index]
                .iter()
                .rev()
                .take(5)
                .take_while(|line| !line.syntax.contains(';'))
                .any(|line| re!(r"^\s*let\s+_\s*=").is_match(line.syntax));
            let window = scan.syntax_window(index, 12);
            if let Some(capture) = re!(r"\b(?:transaction|txn|tx)\s*\.\s*(rollback|commit)\s*\(\s*\)\s*\.\s*await\s*\.\s*ok\s*\(\s*\)")
                .captures(window)
                .filter(|capture| capture.get(0).is_some_and(|found| found.start() < syntax.len()))
                && !continuation_of_discarded
            {
                let operation = &capture[1];
                scan.add(number, TXN_ROLLBACK_SWALLOW, "Transaction Error Converted to Option", Severity::Critical,
                    format!("{operation} error is converted to Option. Check whether the failure is observable and affects recovery."),
                    "Handle the finalization error while preserving the primary error and recovery contract.");
            }
        }
        if syntax.contains("serde_json") {
            let window = scan.syntax_window(index, 16);
            if json_decode_defaults(window, syntax.len()) {
                scan.add(number, JSON_DECODE_DEFAULT, "JSON Decode Failure Defaulted", Severity::High,
                    "JSON decode failure becomes a default value. Verify compatibility policy and whether invalid stored data must be surfaced.",
                    "Propagate a typed decode error, or explicitly handle and observe a documented compatibility fallback.");
            }
        }
        if syntax.contains("filter_map") {
            let window = scan.syntax_window(index, 16);
            if filter_discards_errors(window, syntax.len()) {
                scan.add(number, FILTER_DROPPED_ERROR, "Fallible Items Silently Dropped", Severity::High,
                    "filter_map converts item errors to None. Check whether partial results or lost diagnostics are allowed by the owner.",
                    "Propagate item errors or explicitly record and handle rejected items under the owner contract.");
            }
        }
        if syntax.contains("spawn") {
            let window = scan.syntax_window(index, 128);
            if orphan_task_spawn(window, syntax.len()) {
                scan.add(number, ORPHAN_SPAWN, "Unsupervised Task Spawn", Severity::High,
                    "Unsupervised background task spawned without retaining its JoinHandle. Panics are silently swallowed and the task will not participate in lifecycle shutdown.",
                    "Bind to a JoinHandle, store in a JoinSet or task supervisor, or pass a CancellationToken to manage task lifecycle.");
            }
        }
        if syntax.contains("set_len") && !scan.build_file {
            let set_len = re!(r"\b([A-Za-z_]\w*)\s*\.\s*set_len\s*\(");
            if let Some(captures) = set_len.captures(text) {
                let var = &captures[1];
                scan.add(number, UNSAFE_VEC_SETLEN, "Unchecked Vector Length Mutation", Severity::Critical,
                    format!("Direct invocation of 'set_len' on '{var}' exposes uninitialized memory if capacity or bounds diverge."),
                    "Use resize, extend, or validate length <= capacity() with explicit memory initialization before setting length.");
            }
        }
        if re!(r"^\s*let\s+_\s*=").is_match(text) {
            let mut statement = text.to_owned();
            if !statement.contains(';') {
                for following in scan.lines.iter().skip(index + 1).take(5) {
                    let next = following.syntax.trim();
                    if next.starts_with("pub ")
                        || next.starts_with("fn ")
                        || next.starts_with("async ")
                    {
                        break;
                    }
                    statement.push(' ');
                    statement.push_str(next);
                    if next.contains(';') {
                        break;
                    }
                }
            }
            let propagates = lexical
                .is_some_and(|facts| facts.wildcard_propagates(statement_offset))
                || discarded_result_propagates(&statement).unwrap_or(false);
            if !propagates {
                if let Some(capture) = re!(r"\blet\s+_\s*=\s*(?:\w+\.)?(?:transaction|txn|tx)\s*\.\s*(rollback|commit)\s*\(\s*\)\s*\.\s*await\b").captures(&statement) {
                let operation = &capture[1];
                let fix = if operation == "commit" {
                    "Propagate the commit failure and preserve the operation's retry contract."
                } else {
                    "Handle the rollback failure while preserving the primary operation error."
                };
                scan.add(number, TXN_ROLLBACK_SWALLOW, "Ignored Transaction Finalization Result", Severity::Critical,
                    format!("Ignored {operation} result on a transaction-like value."), fix);
            } else if re!(r"let\s+_\s*=\s*(?:\w+_)?(?:nonce|signal|state)\.get\(\);").is_match(&statement) {
                let boundaries = reactive.get_or_init(|| reactive_boundaries(scan.syntax));
                let boundaries_before = boundaries.partition_point(|boundary| *boundary <= statement_offset);
                if boundaries_before % 2 == 0 {
                    scan.add(number, LEPTOS_DEAD_SIGNAL, "Dead Reactive Signal Read", Severity::High,
                        "Discarded signal read outside a recognized reactive scope. Verify the actual reactive consumer.",
                        "If tracking is required, read the signal in the owning reactive consumer.");
                }
            } else if re!(r"\blet\s+_\s*=\s*(?:(?:tokio|std\s*::\s*thread)\s*::\s*(?:task\s*::\s*)?)?spawn\s*\(").is_match(&statement) {
                // Handled directly by P-ORPHAN-SPAWN above
            } else if re!(r"\b(?:\w+\s*\(|await\b)").is_match(&statement) {
                scan.add(number, ANTI_SWALLOW, "Zero Error Swallowing", Severity::High,
                    "Discarded call result via 'let _ ='. Verify whether it can fail.",
                    "Propagate a required failure or record an explicitly best-effort failure.");
            }
            }
        }
        if re!(r"\b(?:std::hint::)?black_box\s*\(").is_match(text) {
            scan.add(number, ANTI_SWALLOW, "Dummy Compiler Suppression", Severity::High,
                "Abuse of 'black_box' in production service code. Do not fake variable usage to silence linter.",
                "Remove black_box and handle or return the underlying value.");
        }
    }

    if !test_context && !scan.build_file {
        if !scan.cli_file && re!(r"\b(?:println|eprintln|dbg)\s*!\s*[({\[]").is_match(text) {
            scan.add(
                number,
                LOG_RAW_PRINT,
                "Structured Logging Over Raw Print",
                Severity::High,
                "Direct println!, eprintln!, or dbg! in production runtime code. Use tracing::{info, warn, error, debug}!.",
                "Replace with tracing::info!, tracing::warn!, tracing::error!, or tracing::debug!.",
            );
        }

        let typed_error_exempt = scan.cli_file
            || scan.migration
            || scan.file.contains("crates/utils/rustok-doctor")
            || scan.file.contains("/admin/")
            || scan.file.contains("/storefront/")
            || scan.file.ends_with("seo_targets.rs")
            || scan.file.ends_with("seo_audience_targets.rs")
            || scan.file.ends_with("public_comments_snapshot.rs");

        if !typed_error_exempt
            && (scan.file.starts_with("crates/modules/")
                || scan.file.starts_with("crates/libs/")
                || scan.file.starts_with("src/"))
        {
            if let Some(err_type) = bare_result_error_type(text) {
                scan.add(
                    number,
                    TYPED_DOMAIN_ERROR,
                    "Typed Domain Error",
                    Severity::High,
                    format!(
                        "Bare '{err_type}' error type in Result. Domain modules and libraries must use strongly typed errors via thiserror."
                    ),
                    "Define a typed error enum with #[derive(thiserror::Error)] and return that instead.",
                );
            } else if re!(r"\banyhow\s*::").is_match(text) {
                scan.add(
                    number,
                    TYPED_DOMAIN_ERROR,
                    "Typed Domain Error",
                    Severity::High,
                    "Direct use of anyhow in library or domain module. Library crates and domain modules must use strongly typed errors via thiserror.",
                    "Define a typed error enum with #[derive(thiserror::Error)] and return that instead.",
                );
            }
        }

        if !test_context
            && !scan.build_file
            && let Some(captures) =
                re!(r"\bif\s+((?:!\s*)?([a-zA-Z_]\w*)\.(?:is_some|is_ok)\s*\(\s*\))").captures(text)
        {
            let var = &captures[2];
            let window = scan.lines[index..index.saturating_add(6).min(scan.lines.len())]
                .iter()
                .map(|l| l.syntax.trim())
                .collect::<Vec<_>>()
                .join(" ");
            let unwrap_pattern = format!("{var}.unwrap()");
            let expect_prefix = format!("{var}.expect(");
            if window.contains(&unwrap_pattern) || window.contains(&expect_prefix) {
                let guard = captures.get(1).map(|predicate| {
                    let base = lines[index].start + syntax.len() - syntax.trim_start().len();
                    base + predicate.start()..base + predicate.end()
                });
                // The lexical window matches literal receiver/method text.
                // A unique match maps to original bytes; multiple matches
                // are ambiguous, not evidence of a particular unwrap.
                let mut sinks = scan.lines[index..index.saturating_add(6).min(scan.lines.len())]
                    .iter()
                    .flat_map(|line| {
                        let methods = [(&unwrap_pattern, "unwrap"), (&expect_prefix, "expect")];
                        methods.into_iter().flat_map(move |(pattern, method)| {
                            line.syntax
                                .match_indices(pattern.as_str())
                                .map(move |(offset, _)| {
                                    let start = line.start + offset + var.len() + 1;
                                    start..start + method.len()
                                })
                        })
                    });
                let sink = sinks.next().filter(|_| sinks.next().is_none());
                let anchor = guard.as_ref().map(|range| range.start);
                observe_occurrence(number, CHECK_THEN_UNWRAP.id(), anchor, guard.zip(sink));
                let (name, severity, message, fix) = flow_diagnostics::check_then_unwrap(var);
                scan.add(number, CHECK_THEN_UNWRAP, name, severity, message, fix);
            }
        }

        let static_item = static_depth.is_some_and(|scope| depth >= scope)
            || re!(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:static|const)\b").is_match(text)
            || text.contains("Lazy::new")
            || text.contains("LazyLock::new")
            || text.contains("lazy_static!");

        if (async_depth.is_some() || loop_depth.is_some()) && !static_item {
            let client_alloc = re!(
                r"\b(?:reqwest\s*::\s*)?Client\s*::\s*new\s*\(\s*\)|\b(?:reqwest\s*::\s*)?ClientBuilder\s*::\s*new\s*\(\s*\)|\b(?:tokio\s*::\s*net\s*::\s*|std\s*::\s*net\s*::\s*)?UdpSocket\s*::\s*bind\s*\("
            );
            if client_alloc.is_match(text) {
                scan.add(number, CLIENT_PER_REQUEST, "Per-Request Client / Socket Allocation", Severity::High,
                    "Instantiating an HTTP client or socket per async call or in a loop risks socket exhaustion and destroys connection pooling.",
                    "Instantiate once in a long-lived struct, shared state, or static LazyLock and reuse it across requests.");
            }
        }

        if syntax.contains("danger") || syntax.contains("assertion") {
            let tls_bypass = re!(
                r"\b(?:rustls\s*::\s*(?:\w+\s*::\s*)*danger\b|(?:HandshakeSignatureValid|ServerCertVerified)\s*::\s*assertion\s*\(\s*\)|danger_accept_invalid_certs\s*\(\s*true\s*\)|danger_accept_invalid_hostnames\s*\(\s*true\s*\))"
            );
            if let Some(matched) = tls_bypass.find(text) {
                scan.add(number, TLS_DANGER_BYPASS, "Disabled TLS Certificate Verification", Severity::Critical,
                    format!("Disabled TLS certificate or signature verification ('{}'). This bypasses MITM protection.", matched.as_str()),
                    "Verify certificates using trusted root authorities rather than asserting validity.");
            }
        }

        if syntax.contains("from_be_bytes") || syntax.contains("from_le_bytes") {
            let window: Vec<&str> = scan.lines[index..(index + 10).min(scan.lines.len())]
                .iter()
                .map(|l| l.syntax)
                .collect();
            if let Some(var) = unbounded_network_allocation(&window) {
                scan.add(number, UNBOUNDED_ALLOC_OOM, "Unbounded Network Buffer Allocation", Severity::Critical,
                    format!("Vector allocated with length from '{var}' without an upper bound check. Risks Out-Of-Memory panic on malformed headers."),
                    "Validate length <= MAX_PAYLOAD_BYTES (or ensure_frame_size) before allocating the buffer.");
            }
        }

        if !scan.test_file
            && !test_context
            && !scan.build_file
            && !scan.vendored
            && !scan.cli_file
            && !scan.migration
        {
            if re!(r"\.(?:expect|unwrap)\s*\(").is_match(text)
                && !static_item
                && !(text.contains("Regex::new")
                    && (text.contains("static") || text.contains("const")))
                && !scan.has_invariant(index, text)
            {
                scan.add(number, ZERO_PANIC_PROD, "Zero Production Panics", Severity::High,
                    "Calling .expect() or .unwrap() in production path. Return typed DomainError / PortError.",
                    "Use '?' operator with .map_err(DomainError::from) or return Result.");
            }
            if re!(r"\.unwrap_err\s*\(").is_match(text) {
                scan.add(
                    number,
                    ZERO_PANIC_PROD,
                    "Zero Production Panics",
                    Severity::High,
                    "Calling .unwrap_err() in production path. Match on Result explicitly.",
                    "match result { Err(e) => ..., Ok(_) => return Err(...) }",
                );
            }
            if re!(r"\bpanic!\s*\(").is_match(text) {
                scan.add(
                    number,
                    ZERO_PANIC_PROD,
                    "Zero Production Panics",
                    Severity::High,
                    "Calling panic!(...) in production path. Return typed DomainError / PortError.",
                    "return Err(DomainError::from(...));",
                );
            }
            if re!(r"\bunreachable!\s*\(").is_match(text) && !scan.has_invariant(index, text) {
                scan.add(
                    number,
                    ZERO_PANIC_PROD,
                    "Zero Production Panics",
                    Severity::High,
                    "Calling unreachable!(...) in production path. Document invariant or handle branch defensively.",
                    "Use '// INVARIANT:' or return an error/fallback value.",
                );
            }
        }

        if let Some(capture) = re!(
            r"\b(u64|usize|i64|u32)\s*::\s*try_from\s*\([^)]*\.len\(\)\s*\)\s*\.(?:expect|unwrap)\b"
        )
        .captures(text)
        {
            let target = &capture[1];
            let (severity, fix) = match target {
                "u64" => (
                    Severity::Medium,
                    "If the length is usize and the target width is at most 64 bits, a widening cast to u64 is lossless. Otherwise handle the conversion error.",
                ),
                "usize" => (
                    Severity::Medium,
                    "If the length is already usize, remove the redundant conversion. Otherwise retain the target type and handle conversion failure.",
                ),
                _ => (
                    Severity::High,
                    "Preserve the target integer type. Check the admitted length and propagate or handle the conversion error; do not replace a narrowing conversion with an unchecked cast.",
                ),
            };
            scan.add(
                number,
                TRY_FROM_LEN_PANIC,
                "Length Conversion Panic Candidate",
                severity,
                format!("A length conversion to {target} is unwrapped. Verify the source type, target width and admitted range."),
                fix,
            );
        }

        if re!(r"\b(?:as_i64|as_u64)\s*\(\s*\)[^;]*\bas\s+f64\b").is_match(text)
            || re!(r"\blet\s+(?:mut\s+)?\w+\s*:\s*f64\s*=\s*[^;]*\b(?:as_i64|as_u64)\s*\(\s*\)")
                .is_match(text)
        {
            scan.add(
                number,
                LOSSY_JSON_NUMBER,
                "Lossy Floating-Point Conversion of Integer",
                Severity::High,
                "Casting 64-bit integer JSON value to f64. Integers above 2^53 lose precision and round when converted to f64.",
                "Compare integer values in integer domain (i64/i128) rather than converting to f64.",
            );
        }

        if matched_with_literals(
            &*re!(r#"\b(?:claim_lease|claim_execution|acquire_lease)\s*\([^;)]*format!\s*\(\s*"worker-[^"]*"\s*,[^;)]*\)"#),
            code,
            syntax,
        ).is_some() {
            scan.add(
                number,
                DISTRIBUTED_LEASE_OWNER,
                "Non-Unique Distributed Lease Owner",
                Severity::High,
                "Lease owner uses a worker-prefixed format string. Verify whether its arguments provide instance-level uniqueness and whether fencing is required.",
                "Use a stable unique owner identity for the lease lifetime and enforce the storage fencing contract where required.",
            );
        }

        if (text.starts_with("if ") || text.starts_with("let "))
            && re!(r"\b(?:capacity|permits|in_flight|queue_depth)\s*\.\s*load\s*\(").is_match(text)
        {
            let window = scan.syntax_window(index, 6);
            if (window.contains("if ")
                || window.contains(" < ")
                || window.contains(" > ")
                || window.contains(" <= ")
                || window.contains(" >= "))
                && window.contains(".fetch_add(")
                && !window.contains("compare_exchange")
                && !window.contains("fetch_update")
            {
                scan.add(
                    number,
                    ATOMIC_BACKPRESSURE,
                    "Non-Atomic Queue Capacity Reservation",
                    Severity::High,
                    "Load-then-increment sequence on queue capacity. Concurrent tasks can exceed capacity bounds.",
                    "Use compare_exchange or fetch_update loop to reserve queue capacity atomically.",
                );
            }
        }

        if !test_context
            && re!(r"\bDbBackend::Sqlite\s*=>\s*[A-Za-z_]\w*(?:\(\s*\))?\s*,").is_match(text)
        {
            let window = scan.syntax_window(index, 8);
            if window.contains(".lock_exclusive()") && !scan.has_invariant(index, text) {
                scan.add(
                    number,
                    SQLITE_UNLOCKED_RACE,
                    "SQLite Row Lock Bypass",
                    Severity::High,
                    "Bypassing lock_exclusive() for SQLite without documenting immediate transaction isolation.",
                    "Verify that the SQLite transaction uses BEGIN IMMEDIATE or document '// INVARIANT: SQLite immediate transaction'.",
                );
            }
        }

        if !test_context
            && (re!(r"\blet\s+_\s*=\s*[^;]*(?:event_dispatcher|outbox|events_port|event_sink)\s*\.\s*(?:dispatch|publish|enqueue)\s*\(")
                .find(text)
                .is_some_and(|matched| {
                    let mut statement = text[matched.start()..].to_owned();
                    let mut propagates = discarded_result_propagates(&statement);
                    for following in scan.lines.iter().skip(index + 1).take(5) {
                        if propagates.is_some() {
                            break;
                        }
                        statement.push(' ');
                        statement.push_str(following.syntax.trim());
                        propagates = discarded_result_propagates(&statement);
                    }
                    propagates == Some(false)
                })
                || re!(r"[A-Za-z_]\w*\s*\.\s*(?:publish|enqueue)\s*\([^)]*\)\s*\.await\s*\.\s*ok\s*\(\s*\)\s*;").is_match(text))
        {
            scan.add(
                number,
                SILENT_EVENT_DISCARD,
                "Silent Domain Event Discard",
                Severity::High,
                "Possible discarded event publication result via 'let _ =' or '.ok()'. Verify the result type and delivery contract.",
                "Propagate required publication failures or handle them according to the owner delivery contract.",
            );
        }

        if !test_context
            && !text.contains("digest")
            && !text.contains("hasher")
            && !scan.has_invariant(index, text)
            && re!(r"\b(?:bytes|data|slice|payload|buf)\s*\[\s*\d+\s*\.\.\s*\d+\s*\]")
                .is_match(text)
            && !scan
                .lines
                .iter()
                .take(index)
                .rev()
                .take(12)
                .any(|prev| prev.syntax.contains(".len()"))
        {
            scan.add(
                number,
                BYTE_SLICE_PANIC,
                "Unchecked Slice Range Indexing",
                Severity::High,
                "Direct range indexing on byte buffer without length check. Truncated inputs will panic.",
                "Use .get(start..end).ok_or(...) or check buffer.len() >= end before slicing.",
            );
        }
    }

    if !test_context && (re!(r"\b(?:[A-Z0-9_]+_)?SHORT_ID_LEN(?:GTH)?\s*(?::\s*usize)?\s*=\s*12\b|\.\s*simple\s*\(\s*\)\s*\.\s*to_string\s*\(\s*\)\s*\[\s*0?\s*\.\.\s*12\s*\]").is_match(text)
        || re!(r#"(?i)\b(?:route_)?short_(?:id|identity)"?\s+VARCHAR\s*\(\s*12\s*\)"#).is_match(code))
    {
        scan.add(number, ID_ENTROPY, "Bounded Identifier Entropy", Severity::Medium,
            "Possible 12-hex identifier. Verify generator entropy and the uniqueness scope.",
            "Use an owner-defined collision policy and preserve existing route compatibility.");
    }
    if !test_context {
        let mut arm = text.to_owned();
        if text.contains("PermissionScope::None")
            && text.contains("=>")
            && !text.contains(';')
            && !text.contains('}')
        {
            for following in scan.lines.iter().skip(index + 1).take(3) {
                let next = following.syntax.trim();
                arm.push(' ');
                arm.push_str(next);
                if next.contains(';') || next.contains('}') || next.contains(',') {
                    break;
                }
            }
        }
        let success = re!(
            r"\bPermissionScope::None\s*=>\s*(?:\{\s*)?(?:return\s+)?(?:Ok\s*\(\s*(?:true\b|\(\s*\))\s*\)|true\b)"
        );
        if success.find(&arm).is_some_and(|found| {
            let rest = arm[found.end()..].trim_start();
            rest.is_empty()
                || rest
                    .chars()
                    .next()
                    .is_some_and(|character| matches!(character, ',' | ';' | '}'))
        }) {
            scan.add(
                number,
                FAIL_CLOSED,
                "Fail-Closed Security Floor",
                Severity::Critical,
                "PermissionScope::None may grant access. Verify the caller's decision contract.",
                "Return the owner-defined denial value at the authorization boundary.",
            );
        }
    }

    if !test_context && (scan.error_file || scan.services) {
        let direct = re!(
            r#"\b(?:err|error|db_err|sql_err|query_err)\s*(?:\.\s*to_string\s*\(\s*\))?\s*\.\s*contains\s*\(\s*"([^"]+)""#
        );
        let generic = re!(
            r#"\b(?:message|msg|e)\s*(?:\.\s*to_string\s*\(\s*\))?\s*\.\s*contains\s*\(\s*"([^"]+)""#
        );
        let hint = re!(
            r#"(?i)(?:duplicate|unique|violates|constraint|foreign\s*key|not-null|23505|23503|23502|23514|42P01|P0001|deadlock|syntax\s*error|relation\s*"\w+"\s*does\s*not\s*exist)"#
        );
        if matched_with_literals(&direct, code, syntax).is_some()
            || matched_with_literals(&generic, code, syntax)
                .is_some_and(|captures| hint.is_match(&captures[1]))
        {
            scan.add(number, SQLSTATE_DISCRIM, "SQLSTATE Error Mapping", Severity::High,
                "Brittle string matching on error message. Discriminate using SQLSTATE (23505, P0001).",
                "Match on db_err.sql_state() == Some(\"23505\") or \"P0001\".");
        }
    }
    if loop_depth.is_some() && !test_context && !scan.migration
        && !re!(r"^\s*(?:for\s+[^;{]+?\s+in\b|while\b)").is_match(text)
        && re!(r"\.(?:one|all|one_by_id|query_one|query_all)\s*\(\s*&?(?:(?:\w+\.)?\w*(?:txn|tx|transaction|db|conn|pool)\w*)\s*\)\.await").is_match(text)
    {
        scan.add(number, BATCH_QUERY, "Transactional Batching", Severity::High,
            "Suspected N+1 query: database query inside loop body. Batch with Column::Id.is_in(ids).all().",
            "Collect IDs and perform one Entity::find().filter(Column::Id.is_in(ids)).all(txn) before loop.");
    }
    if loop_depth.is_some() && !test_context && !scan.migration
        && !re!(r"^\s*(?:for\s+[^;{]+?\s+in\b|while\b)").is_match(text)
        && re!(r"\b(?:self\.)?(?:fetch|load|get|find|select)_\w+\s*\([^)]*&?(?:(?:\w+\.)?\w*(?:txn|tx|transaction|db|conn|pool)\w*)[^)]*\)\.await").is_match(text)
    {
        scan.add(number, LOOP_HELPER_AWAIT, "N+1 Query in Loop Helper", Severity::High,
            "Suspected hidden N+1 query: calling database helper function inside loop body. Batch before the loop.",
            "Batch retrieve entities before the loop into a HashMap keyed by entity ID.");
    }
    if sql_scope_eligible(has_unprepared_sql, test_context, scan.migration)
        && (syntax.contains("execute_unprepared")
            || text.contains('=')
            || syntax.contains("push_str")
            || syntax.contains("clear"))
    {
        let code_window = scan.code_window(index, 16);
        let syntax_window = scan.syntax_window(index, 16);
        if let Some((anchor, endpoints)) = sql::check(
            code_window,
            syntax_window,
            depth,
            lines[index].start,
            sql_bindings,
        ) {
            observe_occurrence(number, RAW_SQL_INTERP.id(), Some(anchor), endpoints);
            let contract = flow_diagnostics::RAW_SQL;
            scan.add(
                number,
                contract.rule,
                contract.name,
                contract.severity,
                contract.message,
                contract.fix,
            );
        }
    }
    if !test_context {
        let tenant = re!(
            r"\btenant(?:_id)?(?:\s*\.\s*(?:as_ref|as_deref|copied|cloned)\s*\(\s*\))*\s*\.\s*unwrap_or(?:_default\s*\(\s*\)|_else\s*\(\s*(?:\|\|\s*)?(?:(?:uuid\s*::\s*)?Uuid\s*::\s*(?:nil|default)|(?:(?:std|core)\s*::\s*default\s*::\s*)?Default\s*::\s*default)\s*(?:\(\s*\))?\s*\)|\s*\(\s*(?:(?:uuid\s*::\s*)?Uuid\s*::\s*(?:nil|default)|(?:(?:std|core)\s*::\s*default\s*::\s*)?Default\s*::\s*default)\s*\(\s*\)\s*\))"
        );
        let binding = re!(
            r"^\s*let\s+(?:mut\s+)?tenant_id(?:\s*:\s*[^=;]+)?\s*=\s*(?:[A-Za-z_]\w*\s*\.\s*)*[A-Za-z_]\w*(?:\s*\.\s*(?:as_ref|as_deref|copied|cloned)\s*\(\s*\))*\s*\.\s*unwrap_or(?:_default\s*\(\s*\)|_else\s*\(\s*(?:\|\|\s*)?(?:(?:uuid\s*::\s*)?Uuid\s*::\s*(?:nil|default)|(?:(?:std|core)\s*::\s*default\s*::\s*)?Default\s*::\s*default)\s*(?:\(\s*\))?\s*\)|\s*\(\s*(?:(?:uuid\s*::\s*)?Uuid\s*::\s*(?:nil|default)|(?:(?:std|core)\s*::\s*default\s*::\s*)?Default\s*::\s*default)\s*\(\s*\)\s*\))"
        );
        let tenant_binding = binding.is_match(text);
        if tenant.is_match(text) || tenant_binding {
            scan.add(number, TENANT_FALLBACK_LEAK, "Tenant Fallback Leakage", Severity::Critical,
                "Possible default tenant selector. Verify that missing tenant authority fails closed.",
                "tenant_id.ok_or(DomainError::TenantNotFound)?");
        }
        let post_hoc = re!(r"\bif\s+[A-Za-z_]\w*\.tenant_id\s*!=\s*tenant_id\b");
        if post_hoc.is_match(text)
            && !(transport_guard && post_hoc.find_iter(text).count() == 1)
            && !scan.has_invariant(index, text)
        {
            scan.add(number, TENANT_FALLBACK_LEAK, "Post-Hoc In-Memory Tenant Isolation", Severity::Critical,
                "An in-memory tenant identity check is present. Verify whether the entity was loaded through an independently tenant-scoped query or supplied through an authorized boundary.",
                "Keep the defensive check. If loading tenant-owned data, enforce tenant scope in the owner query or equivalent database policy as well.");
        }
        let identity_nil = re!(
            r"\b(?:seller|actor|user|channel|account|order|organization|owner)(?:_id)?(?:\s*\.\s*(?:as_ref|as_deref|copied|cloned)\s*\(\s*\))*\s*\.\s*unwrap_or(?:_else\s*\(\s*(?:\|\|\s*)?(?:(?:uuid\s*::\s*)?Uuid\s*::\s*(?:nil|default))\s*(?:\(\s*\))?\s*\)|\s*\(\s*(?:(?:uuid\s*::\s*)?Uuid\s*::\s*(?:nil|default))\s*(?:\(\s*\))?\s*\))"
        );
        let identity_default = re!(
            r"\b(?:seller|actor|user|channel|account|order|organization|owner)(?:_id)?(?:\s*\.\s*(?:as_ref|as_deref|copied|cloned)\s*\(\s*\))*\s*\.\s*unwrap_or_default\s*\(\s*\)"
        );
        let identity_binding_default = re!(
            r"^\s*let\s+(?:mut\s+)?(?:seller|actor|user|channel|account|order|organization|owner)_id(?:\s*:\s*[^=;]+)?\s*=\s*(?:[A-Za-z_]\w*\s*\.\s*)*[A-Za-z_]\w*(?:\s*\.\s*(?:as_ref|as_deref|copied|cloned)\s*\(\s*\))*\s*\.\s*unwrap_or_default\s*\(\s*\)"
        );
        let is_ui = scan.file.contains("/admin/") || scan.file.contains("/storefront/");
        // Prefer the specific tenant rule for one direct fallback assigned to
        // tenant_id. Do not suppress other independent fallbacks on this line.
        let single_tenant_fallback = tenant_binding
            && re!(r"\.\s*unwrap_or(?:_else|_default)?\s*\(")
                .find_iter(text)
                .count()
                == 1;
        if !single_tenant_fallback
            && (identity_nil.is_match(text)
                || (!is_ui
                    && (identity_default.is_match(text)
                        || identity_binding_default.is_match(text))))
        {
            scan.add(
                number,
                NIL_IDENTITY_FALLBACK,
                "Critical Identity Fallback Leakage",
                Severity::Critical,
                "Possible default identity fallback. Verify the value type and whether absence must fail closed.",
                "Propagate missing required identity or preserve an explicitly documented optional/default identity contract.",
            );
        }
        if re!(r"\b(?:\*?[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)\s*(?:==|!=)\s*(?:uuid::)?Uuid::nil\(\)")
            .is_match(text)
        {
            scan.add(
                number,
                NIL_UUID_COMPARE,
                "Nil UUID Direct Equality Comparison",
                Severity::Medium,
                "Direct comparison with Uuid::nil(). For a uuid::Uuid value, consider the equivalent idiomatic .is_nil() check.",
                "id.is_nil() / !id.is_nil()",
            );
        }
        if !test_context && !scan.test_file && !scan.migration && !scan.vendored {
            if re!(r"\bCode::DeadlineExceeded\b[^;]*=>").is_match(text) {
                let has_cancelled_in_arm = text.contains("Cancelled")
                    || scan.lines[..index].iter().rev().take(2).any(|prev| {
                        prev.syntax.contains("Cancelled") && !prev.syntax.contains("=>")
                    });
                if !has_cancelled_in_arm {
                    scan.add(
                        number,
                        GRPC_DEADLINE_STATUS,
                        "gRPC Deadline Status Missing Cancelled",
                        Severity::High,
                        "Match arm classifies Code::DeadlineExceeded without Code::Cancelled. Tonic converts expired caller deadlines to Cancelled.",
                        "Classify both Code::Cancelled | Code::DeadlineExceeded => PortErrorKind::Timeout.",
                    );
                }
            }
            if has_bounded_facts
                && re!(r"\btracing\s*::\s*(?:trace|debug|info|warn|error)!\s*\(").is_match(text)
            {
                let window = scan.lines[index..(index + 8).min(scan.lines.len())]
                    .iter()
                    .map(|l| l.syntax)
                    .collect::<Vec<_>>()
                    .join(" ");
                let raw_owner_field = re!(
                    r"(?:\?error\b|%error\.message\b|%context\.tenant_id\b|(?:\?|%)request\.(?:scope|checkout_operation_id|cart_id|order_id|token|secret|password|payload|email)\b|\b(?:token|secret|password|cookie|authorization|private_key)\s*=\s*(?:%|\?))"
                );
                if raw_owner_field.is_match(&window) {
                    scan.add(
                        number,
                        BOUNDED_OWNER_FACTS,
                        "Raw Owner Value Logged Alongside Bounded Facts",
                        Severity::High,
                        "Boundary tracing log emits raw owner field alongside bounded sibling facts (*_present, *_length, *_non_nil, *_kind).",
                        "Log bounded facts (*_present, *_length, *_non_nil, *_kind) instead of raw values.",
                    );
                }
            }
        }
        if !test_context
            && !scan.test_file
            && !scan.build_file
            && !scan.cli_file
            && !scan.vendored
            && !scan.migration
            && !scan.file.ends_with("common/settings.rs")
            && re!(r"\bcfg!\s*\(\s*debug_assertions\s*\)").is_match(text)
        {
            scan.add(
                number,
                RELEASE_SECURITY_MODE_DRIFT,
                "Build-Mode Gate Outside Canonical Security Owner",
                Severity::Critical,
                "Security or runtime gate branches on cfg!(debug_assertions) outside common/settings.rs.",
                "Use the host's canonical production security mode resolver rather than ad-hoc debug_assertions checks.",
            );
        }
        if !test_context
            && !scan.test_file
            && !scan.build_file
            && !scan.vendored
            && !dev_only_crates.is_empty()
        {
            // Match a whole simple qualifier chain so names in
            // `crate::helper::...` or `another_dep::helper::...` are not
            // mistaken for uses of a dev dependency named `helper`.
            let roots = re!(
                r"\b(?:r#)?((?:_|\p{XID_Start})\p{XID_Continue}*)\s*::(?:\s*(?:r#)?(?:_|\p{XID_Start})\p{XID_Continue}*\s*::)*"
            );
            let imports = re!(
                r"\b(?:use|extern\s+crate)\s+(?:::)?\s*(?:r#)?((?:_|\p{XID_Start})\p{XID_Continue}*)"
            );
            let start = lines[index].start;
            let referenced: BTreeSet<_> = roots
                .captures_iter(syntax)
                .chain(imports.captures_iter(syntax))
                .filter_map(|capture| capture.get(1))
                .filter(|name| !dev_imports.covers(start + name.start()))
                .map(|name| name.as_str())
                .filter(|root| dev_only_crates.contains(*root))
                .chain(
                    dev_imports
                        .roots
                        .range(start..start + syntax.len())
                        .map(|(_, root)| *root),
                )
                .collect();
            for dev_crate in referenced {
                scan.add(
                    number,
                    DEV_DEP_PROD_LEAK,
                    "Production Code Uses Dev-Only Dependency",
                    Severity::High,
                    format!(
                        "Non-test file references '{dev_crate}', which is declared only under [dev-dependencies] in Cargo.toml."
                    ),
                    format!(
                        "Move '{dev_crate}' to [dependencies] (with optional feature gating if needed) or gate the usage behind #[cfg(test)]."
                    ),
                );
            }
        }
        if publication {
            scan.add(number, OUTBOX_DETACHED, "Transactional Outbox Decoupling", Severity::High,
                "Direct publication in a function with transaction evidence. Verify which mutation the event represents.",
                "Write events for the mutation through the owner outbox in the same transaction.");
        }
    }
    if scan.services && !test_context
        && re!(r"\b(?:let\s+(?:mut\s+)?\w+\s*=|if\s+let\s+Some\(\w+\)\s*=)\s*input\.\w+\.(?:clone\(\)|to_string\(\))").is_match(text)
        && scan.lines.iter().skip(index + 1).take(5).any(|next| next.syntax.contains("validate_") || next.syntax.contains("check_"))
    {
        scan.add(number, HOTPATH_ALLOC, "Premature Input Allocation", Severity::Medium,
            "Cloning input field immediately before a validation check. Validate borrowed reference first.",
            "Validate with &input.field or .as_deref() first, clone only after validation passes.");
    }
}

#[test]
fn migrated_contracts_pin_public_ids_and_severity() {
    use flow_diagnostics::*;
    let contracts = [
        RAW_SQL,
        INVERTED_RESULT_GUARD,
        IGNORED_VALIDATION_RESULT,
        VALIDATION_BEFORE_SUCCESS,
        ADMISSION_TARGET_MISMATCH,
        UNWRAP_TARGET_MISMATCH,
        MUTATION_BEFORE_VALIDATION,
        VALIDATION_RESULT_REPLACED,
        STALE_VALIDATION,
    ];
    let expected = [
        (
            "P-RAW-SQL-INTERP",
            Severity::Critical,
            "Unprepared SQL Interpolation",
        ),
        (
            "P-RUST-INVERTED-RESULT-GUARD",
            Severity::High,
            "Result Guard Returns Opposite Outcome",
        ),
        (
            "P-RUST-IGNORED-VALIDATION-RESULT",
            Severity::High,
            "Validation-Like Call Result Discarded",
        ),
        (
            "P-RUST-VALIDATION-BEFORE-SUCCESS",
            Severity::High,
            "Named Validation Result Before Unconditional Success",
        ),
        (
            "P-RUST-GUARD-TARGET-MISMATCH",
            Severity::High,
            "Admission Check and Mutation Use Different Names",
        ),
        (
            "P-RUST-GUARD-TARGET-MISMATCH",
            Severity::Medium,
            "Guard and Unwrap Use Different Names",
        ),
        (
            "P-RUST-MUTATION-BEFORE-VALIDATION",
            Severity::High,
            "Mutation Precedes Rejecting Validation",
        ),
        (
            "P-RUST-VALIDATION-RESULT-REPLACED",
            Severity::High,
            "Validation Result Replaced With Boolean",
        ),
        (
            "P-RUST-STALE-VALIDATION",
            Severity::High,
            "Checked Value Replaced Before Mutation",
        ),
    ];
    assert_eq!(
        contracts.map(|c| (c.rule.id(), c.severity, c.name)),
        expected
    );
    let (name, severity, message, fix) = check_then_unwrap("value");
    assert_eq!(
        (name, severity),
        ("Check-Then-Unwrap Anti-Pattern", Severity::High)
    );
    assert_eq!(
        message,
        "Check-then-unwrap pattern on 'value'. Checking with .is_some() or .is_ok() followed by .unwrap() or .expect() bypasses type safety and risks panics."
    );
    assert_eq!(
        fix,
        "Use idiomatic pattern matching 'if let Some(val) = value' or 'if let Ok(val) = value'."
    );
}

#[cfg(test)]
mod regex_cache_tests {
    #[test]
    fn regex_cache_reuses_local_handle_and_keeps_thread_search_state_separate() {
        fn matcher() -> std::rc::Rc<::regex::Regex> {
            re!(r"\bworker\d+\b")
        }

        let first = matcher();
        assert!(std::rc::Rc::ptr_eq(&first, &matcher()));
        assert!(first.is_match("worker42"));
        let other = std::thread::spawn(|| {
            let local = matcher();
            assert!(std::rc::Rc::ptr_eq(&local, &matcher()));
            assert!(local.is_match("worker42"));
            std::rc::Rc::as_ptr(&local) as usize
        })
        .join()
        .unwrap();
        assert_ne!(std::rc::Rc::as_ptr(&first) as usize, other);
    }
}

#[cfg(test)]
mod finding_budget_tests {
    use super::*;

    #[test]
    fn ordinary_ast_scan_does_not_retain_parity_occurrence_records() {
        let source = "fn run() { pair(true, false); pair(true, false); }";
        let views = source::lex(source);
        let file = views.parse_rust().unwrap_or_else(|error| panic!("{error}"));
        let lines = views.lines();
        let (plain, unused) = ast::scan_observed(
            Path::new("src/service.rs"),
            &file,
            &lines,
            false,
            true,
            false,
            true,
            false,
        );
        let (observed, occurrences) = ast::scan_observed(
            Path::new("src/service.rs"),
            &file,
            &lines,
            false,
            true,
            false,
            true,
            true,
        );
        assert!(unused.is_empty());
        assert_eq!(plain.len(), observed.len());
        for (left, right) in plain.iter().zip(&observed) {
            assert_eq!(left.line, right.line);
            assert_eq!(left.pattern_id.id(), right.pattern_id.id());
            assert_eq!(left.rule_name, right.rule_name);
            assert_eq!(left.severity, right.severity);
            assert_eq!(left.message, right.message);
            assert_eq!(left.suggested_fix, right.suggested_fix);
        }
        assert_eq!(
            plain
                .iter()
                .filter(|finding| finding.pattern_id == RUST_BOOLEAN_PARAMETER_TRAP)
                .count(),
            1
        );
        assert_eq!(
            occurrences
                .iter()
                .filter(|(_, rule, _)| *rule == RUST_BOOLEAN_PARAMETER_TRAP.id())
                .count(),
            2
        );
    }

    #[test]
    fn native_evidence_limit_discards_incomplete_lexical_and_ast_records() {
        let path = Path::new("src/owner.rs");
        let includes = format!("{}\n", "include!(\"local.rs\");".repeat(2000));
        let unsafe_impls = format!("{}\n", "unsafe impl Send for Owner {} ".repeat(2000));
        for source in [includes, unsafe_impls] {
            assert!(source::rust_input_limit(&source).is_none());
            let (findings, failure) =
                scan_crate_source_with_status(path, &source, &BTreeSet::new());
            assert!(findings.is_empty());
            assert_eq!(failure, Some(ScanFailure::FindingEvidenceLimit { line: 1 }));
        }
    }

    #[test]
    fn native_evidence_budget_preserves_occurrence_count_and_full_line_content() {
        let path = Path::new("src/owner.rs");
        let includes = "include!(\"local.rs\");".repeat(1000);
        let source = format!("{includes}\n// TODO: preserve owner evidence\n");
        let (findings, failure) = scan_crate_source_with_status(path, &source, &BTreeSet::new());
        assert!(failure.is_none(), "{failure:?}");
        let duplicates: Vec<_> = findings
            .iter()
            .filter(|item| item.pattern_id == ZERO_INCLUDE.id())
            .collect();
        assert_eq!(duplicates.len(), 1000);
        assert!(duplicates.iter().all(|item| item.content == includes));
        let marker = findings
            .iter()
            .find(|item| item.pattern_id == UNFINISHED_CODE.id())
            .unwrap();
        assert_eq!(marker.content, "// TODO: preserve owner evidence");
    }
}
