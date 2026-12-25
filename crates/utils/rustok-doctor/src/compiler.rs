use crate::catalog::{Rule, rule::*};

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Confidence, Evidence, Finding, Severity, discovery::Target};

// Cargo streams records that can include full rendered diagnostics.
// Bound each record before allocating or deserializing it; retain only
// unique verification witnesses, under independent memory/work limits.
const MAX_CARGO_RECORD_BYTES: usize = 4 * 1024 * 1024;
const MAX_CARGO_CAPTURE_BYTES: usize = 512 * 1024 * 1024;
const MAX_CARGO_RECORDS: usize = 1_000_000;
const MAX_IMPORT_OBSERVATIONS: usize = 100_000;
const MAX_IMPORT_EVIDENCE_BYTES: usize = 32 * 1024 * 1024;
// Exact and canonical selected paths can be longer than the original
// selection records (including the repeated workspace root).
const MAX_SELECTED_PATH_BYTES: usize = 32 * 1024 * 1024;
// Observation keys do not contain the full selected path or rendered lint
// text. Bound the expanded findings independently before cloning them.
const MAX_IMPORTED_FINDING_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHED_ALIASES: usize = 4096;
const MAX_CACHED_ALIAS_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
struct ImportLimits {
    record_bytes: usize,
    capture_bytes: usize,
    records: usize,
    observations: usize,
    evidence_bytes: usize,
    selected_path_bytes: usize,
    aliases: usize,
    alias_bytes: usize,
}

const IMPORT_LIMITS: ImportLimits = ImportLimits {
    record_bytes: MAX_CARGO_RECORD_BYTES,
    capture_bytes: MAX_CARGO_CAPTURE_BYTES,
    records: MAX_CARGO_RECORDS,
    observations: MAX_IMPORT_OBSERVATIONS,
    evidence_bytes: MAX_IMPORT_EVIDENCE_BYTES,
    selected_path_bytes: MAX_SELECTED_PATH_BYTES,
    aliases: MAX_CACHED_ALIASES,
    alias_bytes: MAX_CACHED_ALIAS_BYTES,
};

fn selected_path_bytes(path: &Path) -> usize {
    std::mem::size_of::<(PathBuf, &PathBuf)>().saturating_add(path.as_os_str().len())
}

fn retain_selected_path<'a>(
    selected: &mut BTreeMap<PathBuf, &'a PathBuf>,
    remaining: &mut usize,
    path: PathBuf,
    target: &'a PathBuf,
    exact: bool,
) -> Result<(), String> {
    use std::collections::btree_map::Entry;
    match selected.entry(path) {
        Entry::Occupied(mut entry) => {
            // An exact path takes priority over a canonical alias;
            // canonical aliases keep the first existing mapping.
            if exact {
                entry.insert(target);
            }
        }
        Entry::Vacant(entry) => {
            *remaining = remaining
                .checked_sub(selected_path_bytes(entry.key()))
                .ok_or("Cargo selected source path index exceeds import budget")?;
            entry.insert(target);
        }
    }
    Ok(())
}

// Cache positive and negative alias resolutions opportunistically. Its
// byte budget includes each owned key and logical map-record slot;
// exhaustion disables additional caching, not source resolution.
fn alias_entry_bytes(path: &Path) -> usize {
    std::mem::size_of::<(PathBuf, Option<&PathBuf>)>().saturating_add(path.as_os_str().len())
}

struct AliasCache<'a> {
    paths: BTreeMap<PathBuf, Option<&'a PathBuf>>,
    remaining: usize,
    max_entries: usize,
}

impl<'a> AliasCache<'a> {
    fn new(max_entries: usize, bytes: usize) -> Self {
        Self {
            paths: BTreeMap::new(),
            remaining: bytes,
            max_entries,
        }
    }

    fn get(&self, path: &Path) -> Option<Option<&'a PathBuf>> {
        self.paths.get(path).copied()
    }

    fn remember(&mut self, path: &Path, resolved: Option<&'a PathBuf>) {
        if self.paths.len() >= self.max_entries || self.paths.contains_key(path) {
            return;
        }
        if let Some(remaining) = self.remaining.checked_sub(alias_entry_bytes(path)) {
            self.remaining = remaining;
            self.paths.insert(path.to_path_buf(), resolved);
        }
    }
}

// Match Path::join semantics while reusing the storage for transient
// diagnostic paths. Only admitted alias-cache keys need their own copy.
fn span_lookup_path<'a>(scratch: &'a mut PathBuf, root: &Path, file: &Path) -> &'a Path {
    scratch.clear();
    scratch.push(root);
    scratch.push(file);
    scratch.as_path()
}

pub(crate) struct CargoDiagnostics {
    pub build_succeeded: bool,
    by_file: BTreeMap<PathBuf, BTreeMap<ObservationKey, Lint>>,
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoMessage<'a> {
    CompilerMessage {
        #[serde(borrow)]
        message: Diagnostic<'a>,
    },
    BuildFinished {
        success: bool,
    },
    #[serde(other)]
    Other,
}

// Keep classification-only strings tied to the current JSON record.
// The retained observation owns its exact lint code independently.
#[derive(Deserialize)]
struct Diagnostic<'a> {
    #[serde(borrow)]
    code: Option<Code<'a>>,
    #[serde(borrow)]
    level: Cow<'a, str>,
    #[serde(default, borrow)]
    message: Cow<'a, str>,
    #[serde(borrow)]
    spans: Vec<Span<'a>>,
    #[serde(default, borrow)]
    children: Vec<DiagnosticChild<'a>>,
}

#[derive(Deserialize)]
struct DiagnosticChild<'a> {
    #[serde(borrow)]
    message: Cow<'a, str>,
}

#[derive(Deserialize)]
struct Code<'a> {
    #[serde(borrow)]
    code: Cow<'a, str>,
}

// Span paths and plain source lines can borrow the current JSON record.
// Only retained verification witnesses need to outlive that record.
#[derive(Deserialize)]
struct Span<'a> {
    #[serde(borrow)]
    file_name: Cow<'a, str>,
    line_start: usize,
    line_end: usize,
    column_start: usize,
    is_primary: bool,
    #[serde(borrow)]
    text: Vec<SpanLine<'a>>,
}

#[derive(Deserialize)]
struct SpanLine<'a> {
    #[serde(borrow)]
    text: Cow<'a, str>,
    #[serde(default)]
    highlight_start: Option<usize>,
    #[serde(default)]
    highlight_end: Option<usize>,
}

// Preserve exact source-verification identity. A conflicting diagnostic
// at the same location but with different span text/range is not a duplicate
// and must still fail the stale-source check.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ObservationKey {
    line_start: usize,
    column_start: usize,
    code: String,
    line_end: usize,
    text: Vec<String>,
}

impl ObservationKey {
    fn evidence_bytes(&self) -> usize {
        // Charge owned capacity, including spare span-line slots and
        // empty strings with allocated text. Identity still uses contents.
        let slots = self
            .text
            .capacity()
            .saturating_mul(std::mem::size_of::<String>());
        let bytes = std::mem::size_of::<Self>()
            .saturating_add(std::mem::size_of::<Lint>())
            .saturating_add(self.code.capacity())
            .saturating_add(slots);
        self.text
            .iter()
            .fold(bytes, |total, line| total.saturating_add(line.capacity()))
    }
}

// Span verification only needs the source prefix ending at the furthest
// selected observation. A later-starting span may end earlier, so use
// the maximum end, not the last key in location order.
fn source_line_index<'a>(
    source: &'a str,
    observations: &BTreeMap<ObservationKey, Lint>,
) -> Vec<&'a str> {
    let ends = observations.keys().map(|span| span.line_end);
    let end = ends.max().unwrap_or(0);
    let source = source.trim_start_matches('\u{feff}');
    source.lines().take(end).collect()
}

// A file group owns its path and map slot independently of its span keys.
fn file_evidence_bytes(path: &Path) -> usize {
    std::mem::size_of::<PathBuf>()
        .saturating_add(std::mem::size_of::<BTreeMap<ObservationKey, Lint>>())
        .saturating_add(path.as_os_str().len())
}

#[derive(Clone, Copy)]
struct Lint {
    rule: Rule,
    name: &'static str,
    severity: Severity,
    confidence: Confidence,
    message: &'static str,
    fix: &'static str,
}

// E0631 is shared by many higher-order functions. Only report the typed
// String conversion case when rustc attributes the bound to Result::map_err.
fn string_map_err_mismatch(message: &Diagnostic<'_>) -> bool {
    message.level == "error"
        && message.children.iter().any(|child| {
            matches!(
                child.message.as_ref(),
                "required by a bound in `Result::<T, E>::map_err`"
                    | "required by a bound in `std::result::Result::<T, E>::map_err`"
            )
        })
        && message.children.iter().any(|child| {
            child.message.lines().any(|line| {
                line.trim_start()
                    .strip_prefix("found function signature `fn(")
                    .and_then(|signature| signature.split_once(") -> "))
                    .is_some_and(|(parameter, _)| {
                        matches!(
                            parameter,
                            "String" | "std::string::String" | "alloc::string::String"
                        )
                    })
            })
        })
}

// Opt-in rustc unused_results establishes an ignored Option, not a
// particular API's Result origin. Import only exact highlighted call.ok();
// statements; other unused results and specialized source-rule shapes
// are deliberately not converted to this failure-review advisory.
fn unused_option(message: &Diagnostic<'_>) -> bool {
    message
        .message
        .strip_prefix("unused result of type `")
        .is_some_and(|ty| {
            ty.ends_with('`')
                && ["Option<", "std::option::Option<", "core::option::Option<"]
                    .iter()
                    .any(|prefix| ty.starts_with(prefix))
        })
}

fn highlighted_statement(span: &Span<'_>) -> Option<String> {
    if span.text.is_empty() || span.text.len() > 32 {
        return None;
    }
    let mut snippet = String::new();
    let mut remaining = 8192_usize;
    for (index, line) in span.text.iter().enumerate() {
        remaining = remaining.checked_sub(line.text.len() + 1)?;
        let start = line.highlight_start?.checked_sub(1)?;
        let end = line.highlight_end?.checked_sub(1)?;
        let width = line.text.chars().count();
        // Rustc highlights a single continuous source range. Do not
        // assemble disjoint fragments into an apparent statement or
        // attribute a statement to a different reported start column.
        if start > end
            || end > width
            || (index == 0 && start + 1 != span.column_start)
            || (index != 0 && start != 0)
            || (index + 1 < span.text.len() && end != width)
        {
            return None;
        }
        snippet.extend(line.text.chars().skip(start).take(end - start));
        snippet.push('\n');
    }
    Some(snippet)
}

fn stripped(expression: &syn::Expr) -> Option<&syn::Expr> {
    let mut expression = expression;
    for _ in 0..16 {
        match expression {
            syn::Expr::Paren(value) if value.attrs.is_empty() => expression = &value.expr,
            syn::Expr::Group(value) if value.attrs.is_empty() => expression = &value.expr,
            _ => return Some(expression),
        }
    }
    None
}

fn checked_unused_option_call_span(span: &Span<'_>) -> Result<bool, crate::source::RustParseError> {
    let Some(source) = highlighted_statement(span) else {
        return Ok(false);
    };
    let wrapped = format!("{{{source}}}");
    crate::source::lex(&wrapped).check_ast_budget()?;
    let Ok(block) = syn::parse_str::<syn::Block>(&wrapped) else {
        return Ok(false);
    };
    let [syn::Stmt::Expr(expression, Some(_))] = block.stmts.as_slice() else {
        return Ok(false);
    };
    let Some(syn::Expr::MethodCall(ok)) = stripped(expression) else {
        return Ok(false);
    };
    if ok.method != "ok" || !ok.attrs.is_empty() || !ok.args.is_empty() || ok.turbofish.is_some() {
        return Ok(false);
    }
    let Some(receiver) = stripped(&ok.receiver) else {
        return Ok(false);
    };
    let receiver = if let syn::Expr::Await(awaited) = receiver {
        if !awaited.attrs.is_empty() {
            return Ok(false);
        }
        let Some(base) = stripped(&awaited.base) else {
            return Ok(false);
        };
        base
    } else {
        receiver
    };
    Ok(match receiver {
        syn::Expr::Call(call) if call.attrs.is_empty() => {
            // Qualified filesystem Result::ok already has source review.
            !matches!(stripped(&call.func), Some(syn::Expr::Path(path))
            if path.qself.is_none() && {
                let mut segments = path.path.segments.iter();
                segments.next().is_some_and(|part| part.ident == "std")
                    && segments.next().is_some_and(|part| part.ident == "fs")
            })
        }
        syn::Expr::MethodCall(call) => {
            call.attrs.is_empty()
                && !matches!(
                    call.method.to_string().as_str(),
                    "commit" | "rollback" | "publish" | "enqueue"
                )
        }
        _ => false,
    })
}

fn lint(code: &str, message: &Diagnostic<'_>) -> Option<Lint> {
    Some(match code {
        "E0631" if string_map_err_mismatch(message) => Lint {
            rule: MAP_ERR_STRING_CONVERSION_MISMATCH,
            name: "Error mapping function has an incompatible argument type",
            severity: Severity::High,
            confidence: Confidence::High,
            message: "Rust found that Result::map_err expects a function accepting the source error, but the supplied function accepts String.",
            fix: "Check the actual error types. Use an explicit typed error conversion or map the error to a String when losing its structure is intentional.",
        },
        "clippy::let_underscore_future" => Lint {
            rule: RUST_LET_UNDERSCORE_FUTURE,
            name: "Future discarded through a wildcard",
            severity: Severity::High,
            confidence: Confidence::High,
            message: "Clippy recognized a future immediately discarded through a wildcard. The discard does not poll the future.",
            fix: "Await the future or hand it to an owned task. Explicitly drop it when abandoning the work is intentional.",
        },
        "let_underscore_lock" => Lint {
            rule: RUST_LET_UNDERSCORE_LOCK,
            name: "Synchronization guard discarded through a wildcard",
            severity: Severity::High,
            confidence: Confidence::High,
            message: "Rust identified a synchronization guard immediately released by a wildcard binding.",
            fix: "Use a named binding whose lifetime covers the critical section. Explicitly drop the guard for intentional immediate release.",
        },
        "clippy::unused_io_amount" => Lint {
            rule: RUST_UNUSED_IO_AMOUNT,
            name: "Partial I/O count discarded",
            severity: Severity::High,
            confidence: Confidence::High,
            message: "Clippy identified an ignored byte count from an I/O operation that permits partial transfer.",
            fix: "Account for the returned byte count or use an operation that implements the required complete-transfer semantics.",
        },
        "static_mut_refs" => Lint {
            rule: RUST_STATIC_MUT_REFERENCE,
            name: "Reference to a mutable static",
            severity: Severity::Critical,
            confidence: Confidence::High,
            message: "Rust identified a reference to a mutable static. Its aliasing guarantees must hold for the reference's lifetime.",
            fix: "Use an immutable static with a locally enforced ownership or synchronization invariant.",
        },
        "clippy::await_holding_refcell_ref" => Lint {
            rule: RUST_AWAIT_HOLDING_REFCELL,
            name: "Dynamic borrow across an await",
            severity: Severity::High,
            confidence: Confidence::Heuristic,
            message: "Clippy flagged a RefCell borrow that may remain active across suspension and conflict with reentrant access.",
            fix: "End the borrow in an inner lexical scope before suspension. Check its actual lifetime when an explicit drop is present.",
        },
        "unused_results" if unused_option(message) => Lint {
            rule: ANTI_SWALLOW,
            name: "Call Error Converted to Option and Discarded",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Rust identified an unused Option at a direct call.ok() statement. If this is Result::ok, both the success value and error details are unobserved. Review the source error contract.",
            fix: "Propagate required errors or explicitly record intentional best-effort outcomes. Do not discard a failure only to silence a must-use diagnostic.",
        },
        "clippy::map_err_ignore" => Lint {
            rule: RUST_ERROR_CAUSE_DISCARDED,
            name: "Error mapping ignores its source",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Clippy found that a map_err closure ignores its source error. This does not establish that the public error should contain the original cause.",
            fix: "Review whether the cause should be retained or recorded at the owning boundary. Preserve intentional redaction and do not expose sensitive details.",
        },
        "clippy::format_push_string" => Lint {
            rule: RUST_STRING_FORMAT_ALLOCATION,
            name: "Temporary format allocation appended to String",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Clippy identified a format! allocation appended to an existing String. The temporary value is copied into the destination.",
            fix: "Review direct formatting with std::fmt::Write or appending fragments. Preserve exact output and formatting error handling; keep the temporary when its owned value is independently required.",
        },
        "clippy::mutex_atomic" | "clippy::mutex_integer" => Lint {
            rule: RUST_LOCK_FOR_ATOMIC,
            name: "Mutex Protecting an Atomic-Capable Scalar",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Clippy identified a scalar mutex construction that may be expressible with an atomic. A typed scalar payload does not prove independent operations or an unchanged synchronization contract.",
            fix: "Consider an atomic only after proving the entire synchronization invariant, target atomic support, memory ordering, and compound update semantics. Keep the mutex for waiting or coordinated protocols.",
        },
        "clippy::or_fun_call" => Lint {
            rule: RUST_EAGER_FALLBACK_ALLOCATION,
            name: "Eager work in a fallback",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Clippy identified work evaluated eagerly in a fallback argument; this does not establish that it allocates.",
            fix: "Review Clippy's lazy fallback suggestion. Preserve observable side effects and evaluation order when changing the call.",
        },
        "clippy::arc_with_non_send_sync" => Lint {
            rule: RUST_ARC_NONSEND_SYNC,
            name: "Arc with a non-Send or non-Sync inner type",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Clippy identified an Arc with an inner type that lacks Send or Sync. Check the owner's sharing requirements.",
            fix: "Use Rc for local ownership when the API permits it, or enforce the required Send and Sync guarantees on shared state.",
        },
        "clippy::cast_possible_truncation"
        | "clippy::cast_possible_wrap"
        | "clippy::cast_precision_loss"
        | "clippy::cast_sign_loss" => Lint {
            rule: RUST_LOSSY_NUMERIC_CAST,
            name: "Potentially lossy numeric cast",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            message: "Clippy identified a cast that can truncate, wrap, lose its sign, or lose precision for some inputs. Review the admitted range.",
            fix: "Use a checked conversion or keep the value in an exact representation. Where a preceding bound proves the cast safe, document and test that bound.",
        },
        _ => return None,
    })
}

fn read_cargo_record(
    input: &mut impl BufRead,
    record: &mut Vec<u8>,
    limit: usize,
) -> io::Result<usize> {
    record.clear();
    crate::discovery::append_bounded_line(input, record, limit)
}

impl CargoDiagnostics {
    pub(crate) fn read(root: &Path, path: &Path, targets: &[Target]) -> Result<Self, String> {
        Self::read_with_limits(root, path, targets, IMPORT_LIMITS)
    }

    fn read_with_limits(
        root: &Path,
        path: &Path,
        targets: &[Target],
        limits: ImportLimits,
    ) -> Result<Self, String> {
        let (input, metadata) = crate::discovery::open_regular_file(path, "Cargo diagnostics")
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.len() > limits.capture_bytes as u64 {
            return Err(format!(
                "{}: Cargo capture exceeds {} byte limit",
                path.display(),
                limits.capture_bytes
            ));
        }
        Self::read_capture(root, path, targets, limits, input)
    }

    fn read_capture(
        root: &Path,
        path: &Path,
        targets: &[Target],
        limits: ImportLimits,
        input: impl Read,
    ) -> Result<Self, String> {
        let mut selected = BTreeMap::new();
        let mut remaining_selected_paths = limits.selected_path_bytes;
        for target in targets {
            let path = root.join(&target.path);
            let canonical =
                fs::canonicalize(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            retain_selected_path(
                &mut selected,
                &mut remaining_selected_paths,
                path,
                &target.path,
                true,
            )
            .and_then(|()| {
                retain_selected_path(
                    &mut selected,
                    &mut remaining_selected_paths,
                    canonical,
                    &target.path,
                    false,
                )
            })
            .map_err(|error| format!("{}: {error}", target.path.display()))?;
        }
        // Cache resolutions of non-exact span paths across repeated diagnostics.
        let mut aliases = AliasCache::new(limits.aliases, limits.alias_bytes);
        let mut path_scratch = PathBuf::new();
        let mut by_file: BTreeMap<PathBuf, BTreeMap<ObservationKey, Lint>> = BTreeMap::new();
        let mut build_succeeded = None;
        let mut retained_observations = 0;
        let mut retained_evidence_bytes = 0;
        let mut input = BufReader::new(input.take(limits.capture_bytes as u64 + 1));
        let mut record = Vec::new();
        let mut line_number = 0;
        let mut remaining_capture_bytes = limits.capture_bytes;

        loop {
            line_number += 1;
            let invalid = |error: &dyn std::fmt::Display| {
                format!("{}:{line_number}: {error}", path.display())
            };
            // Consume at most the tighter remaining budget plus one
            // byte, including ignored and blank records. Metadata alone
            // cannot account for a capture that grows while being read.
            let limit = limits.record_bytes.min(remaining_capture_bytes);
            let bytes = read_cargo_record(&mut input, &mut record, limit)
                .map_err(|error| invalid(&error))?;
            if bytes == 0 {
                break;
            }
            if bytes > remaining_capture_bytes {
                return Err(invalid(&format!(
                    "Cargo capture exceeds {} byte limit",
                    limits.capture_bytes
                )));
            }
            if line_number > limits.records {
                return Err(invalid(&format!(
                    "Cargo capture exceeds {} physical record limit",
                    limits.records
                )));
            }
            remaining_capture_bytes -= bytes;
            if bytes > limits.record_bytes {
                return Err(invalid(&format!(
                    "Cargo record exceeds {} byte limit",
                    limits.record_bytes
                )));
            }
            let line = std::str::from_utf8(&record).map_err(|error| invalid(&error))?;
            let line = if line_number == 1 {
                line.trim_start_matches('\u{feff}')
            } else {
                line
            };
            if line.trim().is_empty() {
                continue;
            }
            if build_succeeded.is_some() {
                return Err(invalid(&"unexpected record after Cargo build-finished"));
            }
            match serde_json::from_str(line).map_err(|error| invalid(&error))? {
                CargoMessage::BuildFinished { success } => build_succeeded = Some(success),
                CargoMessage::CompilerMessage { message } => {
                    let Some(Code { code }) = &message.code else {
                        continue;
                    };
                    if !matches!(message.level.as_ref(), "error" | "warning") {
                        continue;
                    }
                    let code = code.as_ref();
                    let Some(lint) = lint(code, &message) else {
                        continue;
                    };
                    for span in message.spans.into_iter().filter(|span| span.is_primary) {
                        let file = Path::new(span.file_name.as_ref());
                        let span_path = span_lookup_path(&mut path_scratch, root, file);
                        let target = selected.get(span_path).copied().or_else(|| {
                            if let Some(cached) = aliases.get(span_path) {
                                return cached;
                            }
                            let resolved = fs::canonicalize(span_path)
                                .ok()
                                .and_then(|canonical| selected.get(&canonical).copied());
                            aliases.remember(span_path, resolved);
                            resolved
                        });
                        let Some(target) = target else { continue };
                        if code == "unused_results"
                            && !checked_unused_option_call_span(&span)
                                .map_err(|error| invalid(&error))?
                        {
                            continue;
                        }
                        // SpanLine also includes temporary highlight bounds.
                        // Allocate only the retained String slots rather than
                        // reusing its potentially larger Vec allocation.
                        let mut text = Vec::with_capacity(span.text.len());
                        text.extend(span.text.into_iter().map(|line| line.text.into_owned()));
                        let key = ObservationKey {
                            line_start: span.line_start,
                            column_start: span.column_start,
                            code: code.to_owned(),
                            line_end: span.line_end,
                            text,
                        };
                        // Borrow the existing file key for duplicate checks.
                        // Charge its owned path and map slot only on first use,
                        // before allocating either the file group or observation.
                        let file_bytes = match by_file.get(target) {
                            Some(observations) if observations.contains_key(&key) => continue,
                            Some(_) => 0,
                            None => file_evidence_bytes(target),
                        };
                        let bytes = key.evidence_bytes().saturating_add(file_bytes);
                        if retained_observations == limits.observations
                            || bytes > limits.evidence_bytes - retained_evidence_bytes
                        {
                            return Err(invalid(
                                &"Cargo retained diagnostic evidence exceeds import budget",
                            ));
                        }
                        retained_observations += 1;
                        retained_evidence_bytes += bytes;
                        if let Some(observations) = by_file.get_mut(target) {
                            observations.insert(key, lint);
                        } else {
                            by_file.insert(target.clone(), BTreeMap::from([(key, lint)]));
                        }
                    }
                }
                CargoMessage::Other => {}
            }
        }

        Ok(Self {
            build_succeeded: build_succeeded.ok_or_else(|| {
                format!("{}: missing Cargo build-finished record", path.display())
            })?,
            by_file,
        })
    }

    pub(crate) fn findings(&self, path: &Path, source: &str) -> Result<Vec<Finding>, String> {
        self.findings_with_limit(path, source, MAX_IMPORTED_FINDING_BYTES)
    }

    fn findings_with_limit(
        &self,
        path: &Path,
        source: &str,
        limit: usize,
    ) -> Result<Vec<Finding>, String> {
        let Some(observations) = self.by_file.get(path) else {
            return Ok(Vec::new());
        };
        let lines = source_line_index(source, observations);
        let file = crate::source::report_path(path);
        // ObservationKey's ordering begins with line, column and lint
        // code, so all spans for one report location are consecutive.
        // Emit directly in that order, remembering the last admitted
        // location instead of building a second ordered map of findings.
        let mut findings = Vec::new();
        let mut last_location = None;
        let mut remaining = limit;
        let mut exhausted = false;
        for (span, lint) in observations {
            let code = &span.code;
            let first = span.line_start.saturating_sub(1);
            let matching_lines = lines.get(first..span.line_end).filter(|current| {
                span.line_start != 0
                    && span.column_start != 0
                    && !current.is_empty()
                    && current
                        .iter()
                        .copied()
                        .eq(span.text.iter().map(String::as_str))
            });
            let Some([line, ..]) = matching_lines
                .filter(|current| span.column_start <= current[0].chars().count() + 1)
            else {
                return Err(format!(
                    "{file}:{}: {code} diagnostic span does not match selected source; regenerate the Cargo diagnostics from this working tree",
                    span.line_start
                ));
            };
            // Validate every observation, including conflicting span
            // identities, before considering it a duplicate. After resource
            // exhaustion continue validation without retaining more findings.
            if exhausted {
                continue;
            }
            let location = (span.line_start, span.column_start, code.as_str());
            if last_location == Some(location) {
                continue;
            }
            let content = line.trim();
            let bytes = crate::hygiene::finding_bytes(&file, content, lint.message, Some(lint.fix))
                .saturating_add(code.len());
            let Some(next) = remaining.checked_sub(bytes) else {
                exhausted = true;
                continue;
            };
            remaining = next;
            let evidence = if code.starts_with("clippy::") {
                Evidence::Clippy {
                    code: code.clone(),
                    column: span.column_start,
                }
            } else {
                Evidence::Rustc {
                    code: code.clone(),
                    column: span.column_start,
                }
            };
            last_location = Some(location);
            findings.push(Finding {
                pattern_id: lint.rule.id(),
                rule_name: lint.name,
                severity: lint.severity,
                confidence: lint.confidence,
                file: file.clone(),
                line: span.line_start,
                content: content.to_owned(),
                message: lint.message.to_owned(),
                suggested_fix: Some(lint.fix.to_owned()),
                evidence,
            });
        }
        if exhausted {
            return Err(format!(
                "{file}: imported finding evidence exceeds {limit} byte budget"
            ));
        }
        Ok(findings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unused_option_call_span(span: &Span<'_>) -> bool {
        checked_unused_option_call_span(span).unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn cargo_message_borrows_classification_strings_and_preserves_defaults() {
        let plain = r#"{"reason":"compiler-message","message":{"code":{"code":"E0631"},"level":"error","message":"type mismatch","spans":[],"children":[{"message":"required by a bound in `Result::<T, E>::map_err`"},{"message":"found function signature `fn(String) -> String`"}]}}"#;
        let decoded: CargoMessage<'_> = serde_json::from_str(plain).unwrap();
        let CargoMessage::CompilerMessage { message } = decoded else {
            panic!("expected compiler message");
        };
        let code = message.code.as_ref().unwrap();
        assert!(matches!(&code.code, Cow::Borrowed("E0631")));
        assert!(matches!(&message.level, Cow::Borrowed("error")));
        assert!(matches!(&message.message, Cow::Borrowed("type mismatch")));
        assert!(matches!(&message.children[0].message, Cow::Borrowed(_)));
        assert!(lint(code.code.as_ref(), &message).is_some());

        let escaped = plain
            .replace("E0631", r"E\u0030631")
            .replace("error", r"\u0065rror")
            .replace("type mismatch", r"type\u0020mismatch")
            .replace("required by", r"required\u0020by");
        let decoded: CargoMessage<'_> = serde_json::from_str(&escaped).unwrap();
        let CargoMessage::CompilerMessage { message } = decoded else {
            panic!("expected compiler message");
        };
        let code = message.code.as_ref().unwrap();
        assert!(matches!(&code.code, Cow::Owned(_)));
        assert!(matches!(&message.level, Cow::Owned(_)));
        assert!(matches!(&message.message, Cow::Owned(_)));
        assert!(matches!(&message.children[0].message, Cow::Owned(_)));
        assert_eq!(code.code, "E0631");
        assert_eq!(message.message, "type mismatch");
        assert!(lint(code.code.as_ref(), &message).is_some());

        let minimal = r#"{"reason":"compiler-message","message":{"level":"warning","spans":[]}}"#;
        let decoded: CargoMessage<'_> = serde_json::from_str(minimal).unwrap();
        let CargoMessage::CompilerMessage { message } = decoded else {
            panic!("expected compiler message");
        };
        assert!(message.code.is_none());
        assert!(message.message.is_empty());
        assert!(message.children.is_empty());

        let wrong_type = plain.replace(r#""code":"E0631""#, r#""code":42"#);
        assert!(serde_json::from_str::<CargoMessage<'_>>(&wrong_type).is_err());
    }

    #[test]
    fn cargo_message_borrows_plain_span_strings_and_decodes_escaped_strings() {
        let plain = r#"{"reason":"compiler-message","message":{"code":null,"level":"warning","spans":[{"file_name":"src/main.rs","line_start":1,"line_end":1,"column_start":1,"is_primary":true,"text":[{"text":"let x = 1;"}]}]}}"#;
        let decoded: CargoMessage<'_> = serde_json::from_str(plain).unwrap();
        let CargoMessage::CompilerMessage { message } = decoded else {
            panic!("expected compiler message");
        };
        let span = &message.spans[0];
        assert!(matches!(&span.file_name, Cow::Borrowed("src/main.rs")));
        assert!(matches!(&span.text[0].text, Cow::Borrowed("let x = 1;")));

        let escaped = plain
            .replace("src/main.rs", r"src\/main.rs")
            .replace("let x = 1;", r"let \u0078 = 1;");
        let decoded: CargoMessage<'_> = serde_json::from_str(&escaped).unwrap();
        let CargoMessage::CompilerMessage { mut message } = decoded else {
            panic!("expected compiler message");
        };
        let span = &message.spans[0];
        assert!(matches!(&span.file_name, Cow::Owned(_)));
        assert!(matches!(&span.text[0].text, Cow::Owned(_)));
        assert_eq!(span.file_name, "src/main.rs");
        assert_eq!(span.text[0].text, "let x = 1;");
        let owned = message.spans.pop().unwrap().text;
        let text = owned.into_iter().next().unwrap().text.into_owned();
        drop(message);
        drop(escaped);
        assert_eq!(text, "let x = 1;");

        let wrong_type = plain.replace(r#""text":"let x = 1;""#, r#""text":1"#);
        assert!(serde_json::from_str::<CargoMessage<'_>>(&wrong_type).is_err());
    }

    #[test]
    fn cargo_import_requires_regular_capture_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("capture.jsonl");
        fs::write(&path, br#"{"reason":"build-finished","success":true}"#).unwrap();
        let admitted = CargoDiagnostics::read(root, &path, &[]).unwrap();
        assert!(admitted.build_succeeded);

        let directory = root.join("directory");
        fs::create_dir(&directory).unwrap();
        let error = CargoDiagnostics::read(root, &directory, &[]).err().unwrap();
        assert!(error.contains("expected a regular Cargo diagnostics file"));

        #[cfg(unix)]
        {
            let alias = root.join("alias.jsonl");
            std::os::unix::fs::symlink(&path, &alias).unwrap();
            let admitted = CargoDiagnostics::read(root, &alias, &[]).unwrap();
            assert!(admitted.build_succeeded);

            let socket = root.join("socket.jsonl");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let error = CargoDiagnostics::read(root, &socket, &[]).err().unwrap();
            assert!(error.contains("expected a regular Cargo diagnostics file"));
        }
    }

    #[test]
    fn cargo_record_buffer_caps_growth_and_does_not_retain_probe_byte() {
        let capture = format!("{}\n\n{}tail", "a".repeat(16), "b".repeat(18));
        let mut input = BufReader::with_capacity(3, io::Cursor::new(capture.as_bytes()));
        let mut record = Vec::new();
        assert_eq!(read_cargo_record(&mut input, &mut record, 17).unwrap(), 17);
        assert_eq!(record, format!("{}\n", "a".repeat(16)).into_bytes());
        assert!(record.capacity() <= 17);
        let pointer = record.as_ptr();

        assert_eq!(read_cargo_record(&mut input, &mut record, 17).unwrap(), 1);
        assert_eq!(record, b"\n");
        assert_eq!(record.as_ptr(), pointer);
        assert_eq!(read_cargo_record(&mut input, &mut record, 17).unwrap(), 18);
        assert_eq!(record, vec![b'b'; 17]);
        assert!(record.capacity() <= 17);
        assert_eq!(read_cargo_record(&mut input, &mut record, 17).unwrap(), 4);
        assert_eq!(record, b"tail");
        assert_eq!(read_cargo_record(&mut input, &mut record, 17).unwrap(), 0);
        assert!(record.is_empty());

        let mut input = io::Cursor::new(b"abc");
        let mut record = Vec::new();
        assert_eq!(read_cargo_record(&mut input, &mut record, 3).unwrap(), 3);
        assert_eq!(record, b"abc");
        assert!(record.capacity() <= 3);

        let mut input = io::Cursor::new(b"\n");
        let mut record = Vec::new();
        assert_eq!(read_cargo_record(&mut input, &mut record, 0).unwrap(), 1);
        assert!(record.is_empty());
        assert_eq!(record.capacity(), 0);
        assert_eq!(read_cargo_record(&mut input, &mut record, 0).unwrap(), 0);
    }

    #[test]
    fn cargo_import_caps_total_bytes_and_physical_records() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("capture.jsonl");
        let capture = concat!(
            "\n",
            "{\"reason\":\"compiler-artifact\"}\n",
            "{\"reason\":\"build-finished\",\"success\":true}\n",
            "\n",
        );
        std::fs::write(&path, capture).unwrap();
        let limits = ImportLimits {
            capture_bytes: capture.len(),
            records: 4,
            ..IMPORT_LIMITS
        };
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &[], limits)
                .unwrap()
                .build_succeeded
        );

        let too_many_records = ImportLimits {
            records: 3,
            ..limits
        };
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &[], too_many_records)
                .err()
                .unwrap()
                .contains("Cargo capture exceeds 3 physical record limit")
        );
        let too_many_bytes = ImportLimits {
            capture_bytes: capture.len() - 1,
            ..limits
        };
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &[], too_many_bytes)
                .err()
                .unwrap()
                .contains("Cargo capture exceeds")
        );
        // Exercise the streaming limit independently of the regular-file
        // size preflight, including the blank line after build-finished.
        assert!(
            CargoDiagnostics::read_capture(
                root,
                &path,
                &[],
                too_many_bytes,
                std::io::Cursor::new(capture.as_bytes()),
            )
            .err()
            .unwrap()
            .contains("capture.jsonl:4: Cargo capture exceeds")
        );
    }

    #[test]
    fn cargo_span_lookup_reuses_relative_storage_and_retains_only_cached_keys() {
        let root = Path::new("workspace");
        let target = PathBuf::from("source.rs");
        let mut scratch = PathBuf::with_capacity(root.as_os_str().len() + 256);
        let first = root.join("nested/../source.rs");
        let mut cache = AliasCache::new(1, alias_entry_bytes(&first));
        let path = span_lookup_path(&mut scratch, root, Path::new("nested/../source.rs"));
        assert_eq!(path, first);
        let pointer = path.as_os_str().as_encoded_bytes().as_ptr();
        cache.remember(path, Some(&target));
        let path = span_lookup_path(&mut scratch, root, Path::new("other/日本語.rs"));
        assert_eq!(path, root.join("other/日本語.rs"));
        assert_eq!(path.as_os_str().as_encoded_bytes().as_ptr(), pointer);
        cache.remember(path, None);
        assert_eq!(cache.remaining, 0);
        assert_eq!(cache.get(path), None);
        assert_eq!(cache.get(&first), Some(Some(&target)));

        let dir = tempfile::tempdir().unwrap();
        let absolute = dir.path().join("absolute.rs");
        for file in [absolute, PathBuf::from(""), target.clone()] {
            let expected = root.join(&file);
            assert_eq!(span_lookup_path(&mut scratch, root, &file), expected);
        }
    }

    #[test]
    fn cargo_alias_cache_accounts_paths_and_slots_without_changing_resolution() {
        let first = PathBuf::from("first/alias.rs");
        let second = PathBuf::from("second/alias.rs");
        let target = PathBuf::from("source.rs");
        let first_bytes = alias_entry_bytes(&first);
        let second_bytes = alias_entry_bytes(&second);
        let mut cache = AliasCache::new(2, first_bytes + second_bytes);
        cache.remember(&first, Some(&target));
        assert_eq!(cache.remaining, second_bytes);
        cache.remember(&first, None);
        assert_eq!(cache.remaining, second_bytes);
        assert_eq!(cache.get(&first), Some(Some(&target)));
        cache.remember(&second, None);
        assert_eq!(cache.remaining, 0);
        assert_eq!(cache.get(&second), Some(None));
        cache.remember(Path::new("extra.rs"), Some(&target));
        assert_eq!(cache.paths.len(), 2);

        let mut too_small = AliasCache::new(2, first_bytes - 1);
        too_small.remember(&first, Some(&target));
        assert_eq!(too_small.get(&first), None);
        let mut count_limited = AliasCache::new(1, first_bytes + second_bytes);
        count_limited.remember(&first, Some(&target));
        count_limited.remember(&second, None);
        assert_eq!(count_limited.get(&second), None);
        assert_eq!(count_limited.remaining, second_bytes);

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join(&target), "// example").unwrap();
        let targets = [Target {
            path: target.clone(),
            blob: None,
        }];
        let record = serde_json::json!({
            "reason": "compiler-message",
            "message": {
                "code": {"code": "clippy::cast_possible_truncation"},
                "level": "warning",
                "spans": [{
                    "file_name": "nested/../source.rs",
                    "line_start": 1, "line_end": 1, "column_start": 1,
                    "is_primary": true, "text": [{"text": "// example"}]
                }]
            }
        });
        let capture = format!(
            "{record}\n{record}\n{}",
            r#"{"reason":"build-finished","success":true}"#
        );
        let path = root.join("capture.jsonl");
        let uncached = ImportLimits {
            alias_bytes: 0,
            ..IMPORT_LIMITS
        };
        let read = |limits| {
            CargoDiagnostics::read_capture(root, &path, &targets, limits, capture.as_bytes())
                .unwrap()
                .findings(&target, "// example")
                .unwrap()
        };
        let normal = read(IMPORT_LIMITS);
        assert_eq!(normal.len(), 1);
        assert_eq!(read(uncached), normal);
    }

    #[test]
    fn cargo_import_bounds_selected_path_index_and_preserves_exact_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let target = Target {
            path: PathBuf::from("selected.rs"),
            blob: None,
        };
        let absolute = root.join(&target.path);
        fs::write(&absolute, "fn example() {}").unwrap();
        let canonical = fs::canonicalize(&absolute).unwrap();
        let bytes = selected_path_bytes(&absolute)
            + if canonical == absolute {
                0
            } else {
                selected_path_bytes(&canonical)
            };
        let capture = br#"{"reason":"build-finished","success":true}"#;
        let path = root.join("capture.jsonl");
        let targets = [target];
        let limits = ImportLimits {
            selected_path_bytes: bytes,
            ..IMPORT_LIMITS
        };
        assert!(
            CargoDiagnostics::read_capture(&root, &path, &targets, limits, capture.as_slice())
                .unwrap()
                .build_succeeded
        );
        let below = ImportLimits {
            selected_path_bytes: bytes - 1,
            ..limits
        };
        let error =
            CargoDiagnostics::read_capture(&root, &path, &targets, below, capture.as_slice())
                .err()
                .unwrap();
        assert!(error.contains("selected source path index exceeds import budget"));

        let first = PathBuf::from("first.rs");
        let second = PathBuf::from("second.rs");
        let mut selected = BTreeMap::new();
        let mut remaining = selected_path_bytes(&absolute);
        retain_selected_path(
            &mut selected,
            &mut remaining,
            absolute.clone(),
            &first,
            false,
        )
        .unwrap();
        retain_selected_path(
            &mut selected,
            &mut remaining,
            absolute.clone(),
            &second,
            false,
        )
        .unwrap();
        assert_eq!(selected[&absolute], &first);
        retain_selected_path(
            &mut selected,
            &mut remaining,
            absolute.clone(),
            &second,
            true,
        )
        .unwrap();
        assert_eq!(selected[&absolute], &second);
        assert_eq!(remaining, 0);
        assert!(
            retain_selected_path(
                &mut selected,
                &mut remaining,
                root.join("other.rs"),
                &first,
                true,
            )
            .is_err()
        );
        assert_eq!(selected.len(), 1);
    }

    #[test]
    fn cargo_observation_evidence_charges_spare_slots_and_string_capacity() {
        let mut code = String::with_capacity(128);
        code.push_str("let_underscore_lock");
        let mut line = String::with_capacity(256);
        line.push_str("let _ = lock;");
        let empty = String::with_capacity(64);
        let mut text = Vec::with_capacity(8);
        text.push(line);
        text.push(empty);
        let expected = std::mem::size_of::<ObservationKey>()
            + std::mem::size_of::<Lint>()
            + code.capacity()
            + text.capacity() * std::mem::size_of::<String>()
            + text.iter().map(String::capacity).sum::<usize>();
        let key = ObservationKey {
            line_start: 1,
            column_start: 1,
            line_end: 2,
            code,
            text,
        };
        assert_eq!(key.evidence_bytes(), expected);

        let compact = ObservationKey {
            line_start: 1,
            column_start: 1,
            line_end: 2,
            code: "let_underscore_lock".to_owned(),
            text: vec!["let _ = lock;".to_owned(), String::new()],
        };
        assert!(key == compact);
        assert!(key.evidence_bytes() > compact.evidence_bytes());
    }

    #[test]
    fn cargo_import_accounts_for_retained_file_groups_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("capture.jsonl");
        let first = PathBuf::from("first.rs");
        let second = PathBuf::from("another.rs");
        let text = "// example";
        let code = "clippy::cast_possible_truncation";
        for source in [&first, &second] {
            std::fs::write(root.join(source), text).unwrap();
        }
        let targets = [&first, &second].map(|path| Target {
            path: path.clone(),
            blob: None,
        });
        let record = |file: &Path, column: usize| {
            serde_json::json!({
                "reason": "compiler-message",
                "message": {
                    "code": {"code": code},
                    "level": "warning",
                    "spans": [{"file_name":file,"line_start":1,"line_end":1,
                        "column_start":column,"is_primary":true,"text":[{"text":text}]}]
                }
            })
        };
        let write_capture = |records: &[serde_json::Value]| {
            let mut lines: Vec<_> = records.iter().map(ToString::to_string).collect();
            lines.push(r#"{"reason":"build-finished","success":true}"#.to_owned());
            std::fs::write(&path, lines.join("\n")).unwrap();
        };
        let key_bytes = ObservationKey {
            line_start: 1,
            column_start: 1,
            line_end: 1,
            code: code.to_owned(),
            text: vec![text.to_owned()],
        }
        .evidence_bytes();
        let group_bytes = |path: &Path| {
            std::mem::size_of::<PathBuf>()
                + std::mem::size_of::<BTreeMap<ObservationKey, Lint>>()
                + path.as_os_str().len()
        };
        let exact = 2 * key_bytes + group_bytes(&first);
        let limits = ImportLimits {
            evidence_bytes: exact,
            ..IMPORT_LIMITS
        };
        write_capture(&[record(&first, 1), record(&first, 1), record(&first, 2)]);
        let diagnostics =
            CargoDiagnostics::read_with_limits(root, &path, &targets, limits).unwrap();
        assert_eq!(diagnostics.by_file.len(), 1);
        assert_eq!(diagnostics.by_file[&first].len(), 2);
        for key in diagnostics.by_file[&first].keys() {
            assert_eq!(key.text.capacity(), key.text.len());
        }

        let below = ImportLimits {
            evidence_bytes: exact - 1,
            ..limits
        };
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &targets, below)
                .err()
                .unwrap()
                .contains("retained diagnostic evidence")
        );

        write_capture(&[record(&first, 1), record(&second, 2)]);
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &targets, limits)
                .err()
                .unwrap()
                .contains("retained diagnostic evidence")
        );
        let both = ImportLimits {
            evidence_bytes: exact + group_bytes(&second),
            ..limits
        };
        let diagnostics = CargoDiagnostics::read_with_limits(root, &path, &targets, both).unwrap();
        assert_eq!(diagnostics.by_file.len(), 2);
        assert_eq!(diagnostics.by_file[&first].len(), 1);
        assert_eq!(diagnostics.by_file[&second].len(), 1);
    }

    #[test]
    fn cargo_import_budgets_unique_evidence_without_losing_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("cargo.jsonl");
        let text = "pub fn check() {}";
        std::fs::write(root.join("selected.rs"), text).unwrap();
        let targets = [Target {
            path: PathBuf::from("selected.rs"),
            blob: None,
        }];
        let record = |line: usize, text: &str| {
            serde_json::json!({
                "reason": "compiler-message",
                "message": {
                    "code": {"code": "let_underscore_lock"},
                    "level": "warning",
                    "spans": [{"file_name":"selected.rs","line_start":line,"line_end":line,
                        "column_start":1,"is_primary":true,"text":[{"text":text}]}]
                }
            })
        };
        let write = |messages: &[serde_json::Value]| {
            let mut lines: Vec<_> = messages.iter().map(ToString::to_string).collect();
            lines.push(r#"{"reason":"build-finished","success":true}"#.to_owned());
            std::fs::write(&path, lines.join("\n")).unwrap();
        };
        let mut limits = ImportLimits {
            observations: 1,
            ..IMPORT_LIMITS
        };
        write(&[record(1, text), record(1, text), record(1, text)]);
        let result = CargoDiagnostics::read_with_limits(root, &path, &targets, limits).unwrap();
        assert_eq!(result.by_file[Path::new("selected.rs")].len(), 1);
        assert_eq!(
            result
                .findings(Path::new("selected.rs"), text)
                .unwrap()
                .len(),
            1
        );
        write(&[record(1, text), record(1, "different text")]);
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &targets, limits)
                .err()
                .unwrap()
                .contains("retained diagnostic evidence")
        );
        limits.observations = 2;
        let result = CargoDiagnostics::read_with_limits(root, &path, &targets, limits).unwrap();
        assert_eq!(result.by_file[Path::new("selected.rs")].len(), 2);
        assert!(result.findings(Path::new("selected.rs"), text).is_err());
        limits.evidence_bytes = 1;
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &targets, limits)
                .err()
                .unwrap()
                .contains("retained diagnostic evidence")
        );
        limits.record_bytes = 8;
        assert!(
            CargoDiagnostics::read_with_limits(root, &path, &targets, limits)
                .err()
                .unwrap()
                .contains("record exceeds 8 byte limit")
        );
    }

    #[test]
    fn cargo_source_line_index_stops_at_furthest_observation_end() {
        let path = PathBuf::from("selected.rs");
        let code = "clippy::cast_possible_truncation";
        let diagnostic = Diagnostic {
            code: None,
            level: Cow::Borrowed("warning"),
            message: Cow::Borrowed(""),
            spans: Vec::new(),
            children: Vec::new(),
        };
        let lint = lint(code, &diagnostic).unwrap();
        let key = |line_start, line_end, text: &[&str]| ObservationKey {
            code: code.to_owned(),
            line_start,
            line_end,
            column_start: 1,
            text: text.iter().map(|line| (*line).to_owned()).collect(),
        };
        let prefix = "\u{feff}// 日本語\r\n// two\r\n// three\n";
        let source = format!("{prefix}{}", "// trailing text\n".repeat(10_000));
        let observations = BTreeMap::from([
            (key(1, 3, &["// 日本語", "// two", "// three"]), lint),
            (key(2, 2, &["// two"]), lint),
        ]);
        let index = source_line_index(&source, &observations);
        assert_eq!(index, ["// 日本語", "// two", "// three"]);
        assert!(source_line_index(&source, &BTreeMap::new()).is_empty());

        let mut diagnostics = CargoDiagnostics {
            build_succeeded: true,
            by_file: BTreeMap::from([(path.clone(), observations)]),
        };
        let findings = diagnostics.findings(&path, &source).unwrap();
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].line, 1);
        assert_eq!(findings[1].line, 2);

        let observations = diagnostics.by_file.get_mut(&path).unwrap();
        observations.insert(key(3, usize::MAX, &["// three"]), lint);
        let index = source_line_index(prefix, observations);
        assert_eq!(index, ["// 日本語", "// two", "// three"]);
        let error = diagnostics.findings(&path, prefix).unwrap_err();
        assert!(error.contains("diagnostic span does not match selected source"));
    }

    #[test]
    fn imported_finding_budget_charges_rendered_path_and_deduplicates_verified_spans() {
        let path = PathBuf::from("long-directory".repeat(100)).join("selected.rs");
        let code = "clippy::cast_possible_truncation";
        let diagnostic = Diagnostic {
            code: None,
            level: Cow::Borrowed("warning"),
            message: Cow::Borrowed(""),
            spans: Vec::new(),
            children: Vec::new(),
        };
        let lint = lint(code, &diagnostic).unwrap();
        let key = |line_start, column_start, text: &[&str]| ObservationKey {
            code: code.to_owned(),
            line_start,
            column_start,
            line_end: line_start + text.len() - 1,
            text: text.iter().map(|line| (*line).to_owned()).collect(),
        };
        let source = "// x\n// y\n";
        let observations = BTreeMap::from([
            (key(1, 1, &["// x"]), lint),
            (key(1, 1, &["// x", "// y"]), lint),
        ]);
        let mut diagnostics = CargoDiagnostics {
            build_succeeded: true,
            by_file: BTreeMap::from([(path.clone(), observations)]),
        };
        let result = diagnostics.findings(&path, source).unwrap();
        assert_eq!(result.len(), 1);
        let exact = result[0].accounted_bytes();
        assert_eq!(
            diagnostics
                .findings_with_limit(&path, source, exact)
                .unwrap(),
            result
        );
        assert!(
            diagnostics
                .findings_with_limit(&path, source, exact - 1)
                .unwrap_err()
                .contains("imported finding evidence exceeds")
        );
        diagnostics
            .by_file
            .get_mut(&path)
            .unwrap()
            .insert(key(1, 2, &["// x"]), lint);
        let mut other_code = key(1, 1, &["// x"]);
        other_code.code = "clippy::cast_possible_wrap".to_owned();
        diagnostics
            .by_file
            .get_mut(&path)
            .unwrap()
            .insert(other_code, lint);
        let expanded = diagnostics.findings(&path, source).unwrap();
        assert_eq!(expanded.len(), 3);
        let positions: Vec<_> = expanded
            .iter()
            .map(|finding| match &finding.evidence {
                Evidence::Clippy { code, column } => (finding.line, *column, code.as_str()),
                _ => panic!("expected Clippy evidence"),
            })
            .collect();
        assert_eq!(
            positions,
            [
                (1, 1, "clippy::cast_possible_truncation"),
                (1, 1, "clippy::cast_possible_wrap"),
                (1, 2, "clippy::cast_possible_truncation"),
            ]
        );
        assert!(
            diagnostics
                .findings_with_limit(&path, source, exact)
                .unwrap_err()
                .contains("imported finding evidence exceeds")
        );
        diagnostics
            .by_file
            .get_mut(&path)
            .unwrap()
            .insert(key(2, 1, &["stale"]), lint);
        assert!(
            diagnostics
                .findings_with_limit(&path, source, exact)
                .unwrap_err()
                .contains("diagnostic span does not match selected source")
        );
    }

    fn span<'a>(lines: &[&'a str], ranges: &[(usize, usize)]) -> Span<'a> {
        Span {
            file_name: Cow::Borrowed("src/main.rs"),
            line_start: 1,
            line_end: lines.len(),
            column_start: ranges.first().map_or(0, |(start, _)| *start),
            is_primary: true,
            text: lines
                .iter()
                .zip(ranges)
                .map(|(text, (start, end))| SpanLine {
                    text: Cow::Borrowed(*text),
                    highlight_start: Some(*start),
                    highlight_end: Some(*end),
                })
                .collect(),
        }
    }

    #[test]
    fn unused_results_import_requires_option_and_exact_discarded_ok_span() {
        let message = |ty: &str| Diagnostic {
            code: Some(Code {
                code: Cow::Borrowed("unused_results"),
            }),
            level: Cow::Borrowed("warning"),
            message: Cow::Owned(format!("unused result of type `{ty}`")),
            spans: Vec::new(),
            children: Vec::new(),
        };
        assert!(lint("unused_results", &message("Option<()>")).is_some());
        assert!(lint("unused_results", &message("Vec<u8>")).is_none());
        let line = "    change(value, fail).ok();";
        assert!(unused_option_call_span(&span(
            &[line],
            &[(5, line.chars().count() + 1)]
        )));
        let prefix = "let _label = \"é\"; ";
        let full = format!("{prefix}operation().ok(); unrelated();");
        let start = prefix.chars().count() + 1;
        let end = start + "operation().ok();".chars().count();
        assert!(unused_option_call_span(&span(&[&full], &[(start, end)])));
        let lines = ["  operation()", "    .await", "    .ok();"];
        let ranges = [(3, 14), (1, 11), (1, 11)];
        assert!(unused_option_call_span(&span(&lines, &ranges)));

        let mut mismatched = span(&[line], &[(5, line.chars().count() + 1)]);
        mismatched.column_start = 1;
        assert!(!unused_option_call_span(&mismatched));
        assert!(!unused_option_call_span(&span(
            &["operation(); extra()", ".ok();"],
            &[(1, 12), (1, 7)]
        )));
        assert!(!unused_option_call_span(&span(
            &["operation()", "ignored .ok();"],
            &[(1, 12), (9, 15)]
        )));
        for source in [
            "operation();",
            "let retained = operation().ok();",
            "operation().ok().flatten();",
            "transaction.commit().await.ok();",
            "outbox.publish(event).await.ok();",
            "std::fs::read(path).ok();",
            "operation().ok(); other();",
            "operation().ok()",
        ] {
            assert!(
                !unused_option_call_span(&span(&[source], &[(1, source.chars().count() + 1)])),
                "{source}"
            );
        }
        assert!(!unused_option_call_span(&span(
            &[line],
            &[(0, line.len() + 1)]
        )));
        let mut old = span(&[line], &[(5, line.len() + 1)]);
        old.text[0].highlight_end = None;
        assert!(!unused_option_call_span(&old));
    }
}
