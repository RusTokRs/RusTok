use crate::catalog::{Rule, rule::*};

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Confidence, Evidence, Finding, Severity, discovery::Target};

pub(crate) struct CargoDiagnostics {
    pub build_succeeded: bool,
    by_file: BTreeMap<PathBuf, Vec<Observation>>,
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoMessage {
    CompilerMessage {
        message: Diagnostic,
    },
    BuildFinished {
        success: bool,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Diagnostic {
    code: Option<Code>,
    level: String,
    spans: Vec<Span>,
    #[serde(default)]
    children: Vec<DiagnosticChild>,
}

#[derive(Deserialize)]
struct DiagnosticChild {
    message: String,
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

#[derive(Deserialize)]
struct Span {
    file_name: String,
    line_start: usize,
    line_end: usize,
    column_start: usize,
    is_primary: bool,
    text: Vec<SpanLine>,
}

#[derive(Deserialize)]
struct SpanLine {
    text: String,
}

struct Observation {
    lint: Lint,
    span: Span,
    code: String,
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
fn string_map_err_mismatch(message: &Diagnostic) -> bool {
    message.level == "error"
        && message.children.iter().any(|child| {
            matches!(
                child.message.as_str(),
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

fn lint(code: &str, message: &Diagnostic) -> Option<Lint> {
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

impl CargoDiagnostics {
    pub(crate) fn read(root: &Path, path: &Path, targets: &[Target]) -> Result<Self, String> {
        let input = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut selected = BTreeMap::new();
        for target in targets {
            let path = root.join(&target.path);
            let canonical =
                fs::canonicalize(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            selected.insert(path, &target.path);
            selected.entry(canonical).or_insert(&target.path);
        }
        // Cache resolutions of non-exact span paths across repeated diagnostics.
        let mut aliases = BTreeMap::new();
        let mut by_file: BTreeMap<PathBuf, Vec<Observation>> = BTreeMap::new();
        let mut build_succeeded = None;

        for (index, line) in BufReader::new(input).lines().enumerate() {
            let invalid = |error: &dyn std::fmt::Display| {
                format!("{}:{}: {error}", path.display(), index + 1)
            };
            let line = line.map_err(|error| invalid(&error))?;
            let line = if index == 0 {
                line.trim_start_matches('\u{feff}')
            } else {
                &line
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
                    if !matches!(message.level.as_str(), "error" | "warning") {
                        continue;
                    }
                    let Some(lint) = lint(code, &message) else {
                        continue;
                    };
                    for span in message.spans.into_iter().filter(|span| span.is_primary) {
                        let span_path = root.join(&span.file_name);
                        let target = selected.get(&span_path).copied().or_else(|| {
                            *aliases.entry(span_path.clone()).or_insert_with(|| {
                                fs::canonicalize(&span_path)
                                    .ok()
                                    .and_then(|canonical| selected.get(&canonical).copied())
                            })
                        });
                        if let Some(target) = target {
                            by_file
                                .entry(target.clone())
                                .or_default()
                                .push(Observation {
                                    lint,
                                    span,
                                    code: code.clone(),
                                });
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
        let Some(observations) = self.by_file.get(path) else {
            return Ok(Vec::new());
        };
        let lines: Vec<_> = source.trim_start_matches('\u{feff}').lines().collect();
        let file = crate::source::report_path(path);
        let mut findings = BTreeMap::new();
        for Observation { lint, span, code } in observations {
            let first = span.line_start.saturating_sub(1);
            let matching_lines = lines.get(first..span.line_end).filter(|current| {
                span.line_start != 0
                    && span.column_start != 0
                    && !current.is_empty()
                    && current
                        .iter()
                        .copied()
                        .eq(span.text.iter().map(|line| line.text.as_str()))
            });
            let Some([line, ..]) = matching_lines
                .filter(|current| span.column_start <= current[0].chars().count() + 1)
            else {
                return Err(format!(
                    "{file}:{}: {code} diagnostic span does not match selected source; regenerate the Cargo diagnostics from this working tree",
                    span.line_start
                ));
            };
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
            findings
                .entry((span.line_start, span.column_start, code.as_str()))
                .or_insert_with(|| Finding {
                    pattern_id: lint.rule.id(),
                    rule_name: lint.name,
                    severity: lint.severity,
                    confidence: lint.confidence,
                    file: file.clone(),
                    line: span.line_start,
                    content: line.trim().to_owned(),
                    message: lint.message.to_owned(),
                    suggested_fix: Some(lint.fix.to_owned()),
                    evidence,
                });
        }
        Ok(findings.into_values().collect())
    }
}
