use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};

use crate::{Confidence, Evidence, Finding, Severity};

fn severity(value: Severity) -> &'static str {
    match value {
        Severity::Critical => "P0-CRITICAL",
        Severity::High => "P1-HIGH",
        Severity::Medium => "P2-MEDIUM",
    }
}

fn confidence(value: Confidence) -> &'static str {
    match value {
        Confidence::High => "high",
        Confidence::Heuristic => "heuristic",
    }
}

pub(crate) fn build_status(success: bool) -> &'static str {
    if success {
        "Cargo reported a successful build for the imported diagnostics."
    } else {
        "Cargo reported a failed build. The imported diagnostics are incomplete."
    }
}

fn column(finding: &Finding) -> Option<usize> {
    match &finding.evidence {
        Evidence::Rustc { column, .. } | Evidence::Clippy { column, .. } => Some(*column),
        Evidence::Lexical | Evidence::Ast => None,
    }
}

// Optional compiler columns render directly, with a format-specific
// prefix only when present. Source-only findings retain an empty field.
struct DisplayColumn(Option<usize>, &'static str);

impl fmt::Display for DisplayColumn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(value) = self.0 {
            write!(f, "{}{value}", self.1)?;
        }
        Ok(())
    }
}

#[derive(serde::Serialize)]
pub(crate) struct AstParseFailure {
    pub file: String,
    pub baseline: bool,
    // Preserve the existing JSON shape for ordinary AST failures. An
    // admission rejection skipped lexical and compiler-source review too.
    #[serde(skip_serializing_if = "is_false")]
    pub lexical_skipped: bool,
    pub message: String,
}

fn is_false(value: &bool) -> bool {
    !*value
}

// Keep the original failures as the single retained report inventory.
// Format each status line only when a human-readable writer requests it.
pub(crate) fn ast_status(failures: &[AstParseFailure]) -> impl Iterator<Item = String> + '_ {
    let header = (!failures.is_empty()).then(|| {
        if failures.iter().any(|failure| failure.lexical_skipped) {
            format!(
                "AST coverage incomplete: {} file version(s) could not be analyzed; lexical checks continued only for admitted source.",
                failures.len()
            )
        } else {
            format!(
                "AST coverage incomplete: {} file version(s) could not be parsed; lexical checks continued.",
                failures.len()
            )
        }
    });
    header.into_iter().chain(failures.iter().map(|failure| {
        let phase = if failure.baseline {
            "baseline"
        } else {
            "current"
        };
        format!("- {phase} {:?}: {:?}", failure.file, failure.message)
    }))
}

type GroupKey<'a> = (&'a str, Severity, &'a str);

fn group_key(finding: &Finding) -> GroupKey<'static> {
    (finding.pattern_id, finding.severity, finding.rule_name)
}

const TEXT_GROUP_EXAMPLES: usize = 10;

#[derive(Default)]
struct FindingGroup<'a> {
    count: usize,
    examples: Vec<&'a Finding>,
}

fn groups(findings: &[Finding], example_limit: usize) -> BTreeMap<GroupKey<'_>, FindingGroup<'_>> {
    let mut result = BTreeMap::<_, FindingGroup<'_>>::new();
    for run in findings.chunk_by(|a, b| group_key(a) == group_key(b)) {
        let group = result.entry(group_key(&run[0])).or_default();
        group.count += run.len();
        let remaining = example_limit - group.examples.len();
        group.examples.extend(run.iter().take(remaining));
    }
    result
}

fn module(path: &str) -> &str {
    let mut parts = path.split('/');
    while let Some(part) = parts.next() {
        if matches!(
            part,
            "modules" | "libs" | "workers" | "apps" | "ui" | "tools" | "utils"
        ) {
            return parts.next().unwrap_or("root");
        }
    }
    "root"
}

fn scorecard(findings: &[Finding]) -> Vec<(&str, [usize; 5])> {
    let mut counts = BTreeMap::<&str, [usize; 5]>::new();
    // Reports commonly contain consecutive findings for the same file.
    // Resolve its module and map entry once per run, without requiring
    // input order or retaining any additional file index.
    for file_findings in findings.chunk_by(|a, b| a.file == b.file) {
        let values = counts.entry(module(&file_findings[0].file)).or_default();
        for finding in file_findings {
            values[match finding.severity {
                Severity::Critical => 0,
                Severity::High => 1,
                Severity::Medium => 2,
            }] += 1;
            values[if finding.confidence == Confidence::High {
                3
            } else {
                4
            }] += 1;
        }
    }
    let mut result: Vec<_> = counts.into_iter().collect();
    // The module name is a unique final tie breaker.
    result.sort_unstable_by(|a, b| {
        b.1[3]
            .cmp(&a.1[3])
            .then(b.1[0].cmp(&a.1[0]))
            .then(b.1[1].cmp(&a.1[1]))
            .then(a.0.cmp(b.0))
    });
    result
}

// Shared predicate for human-readable report values and security locations.
pub(crate) fn display_control(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

// Keep untrusted report data on one visible line.
pub(crate) fn text_value(value: &str) -> Cow<'_, str> {
    let Some(start) = value.find(display_control) else {
        return Cow::Borrowed(value);
    };
    let mut escaped = String::with_capacity(value.len());
    escaped.push_str(&value[..start]);
    for ch in value[start..].chars() {
        if display_control(ch) {
            escaped.extend(ch.escape_default());
        } else {
            escaped.push(ch);
        }
    }
    Cow::Owned(escaped)
}

pub(crate) fn print(
    findings: &[Finding],
    count: usize,
    target: &str,
    summary_only: bool,
    suggestions: bool,
    score: bool,
    stdout: &mut impl Write,
) -> io::Result<()> {
    writeln!(
        stdout,
        "======================================================================"
    )?;
    writeln!(stdout, " RusToK Domain Hygiene & Anti-Slop Scanner")?;
    writeln!(
        stdout,
        " Canonical Reference: docs/standards/logic-hygiene-patterns.md"
    )?;
    writeln!(stdout, " Target: {}", text_value(target))?;
    writeln!(
        stdout,
        "======================================================================"
    )?;
    writeln!(
        stdout,
        "Scanned {count} Rust file(s). Found {} finding(s).\n",
        findings.len()
    )?;
    if findings.is_empty() {
        writeln!(
            stdout,
            "No findings for the selected rules and source files."
        )?;
        return Ok(());
    }
    if summary_only || score || count > 30 {
        writeln!(stdout, "\nPLATFORM HYGIENE SCORECARD (BY MODULE)")?;
        writeln!(
            stdout,
            "{:<34} | {:>4} | {:>4} | {:>4} | {:>15} | Heuristic",
            "Module / Component", "P0", "P1", "P2", "High confidence"
        )?;
        for (name, values) in scorecard(findings) {
            writeln!(
                stdout,
                "{:<34} | {:>4} | {:>4} | {:>4} | {:>15} | {}",
                text_value(name),
                values[0],
                values[1],
                values[2],
                values[3],
                values[4]
            )?;
        }
    }
    if summary_only {
        return Ok(());
    }
    // Count every occurrence without retaining references to examples
    // beyond the existing text-report display limit.
    for ((pattern, impact, name), group) in groups(findings, TEXT_GROUP_EXAMPLES) {
        writeln!(
            stdout,
            "=== [{}] {pattern}: {} ({} occurrence(s)) ===",
            severity(impact),
            name,
            group.count
        )?;
        for finding in &group.examples {
            let column = DisplayColumn(column(finding), ":");
            writeln!(
                stdout,
                "  {}:{}{column} [{}] ({})",
                text_value(&finding.file),
                finding.line,
                confidence(finding.confidence),
                finding.evidence.label(),
            )?;
            writeln!(stdout, "    Line:    {}", text_value(&finding.content))?;
            writeln!(stdout, "    Fix:     {}", text_value(&finding.message))?;
            if suggestions && let Some(fix) = &finding.suggested_fix {
                writeln!(stdout, "    Suggest: {}", text_value(fix))?;
            }
            writeln!(stdout)?;
        }
        if group.count > group.examples.len() {
            writeln!(
                stdout,
                "  ... and {} more occurrences omitted.\n",
                group.count - group.examples.len()
            )?;
        }
    }
    Ok(())
}

pub(crate) fn csv(findings: &[Finding], output: &mut impl Write) -> io::Result<()> {
    // The explicit header is required even when there are no findings.
    let mut writer = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(output);
    writer.write_record([
        "pattern_id",
        "rule_name",
        "severity",
        "file",
        "line",
        "snippet",
        "message",
        "suggested_fix",
        "confidence",
        "evidence",
        "column",
    ])?;
    for finding in findings {
        // Let the CSV serializer write numeric fields directly rather
        // than allocating decimal strings. None remains an empty column.
        writer.serialize((
            finding.pattern_id,
            finding.rule_name,
            severity(finding.severity),
            &finding.file,
            finding.line,
            finding.content.trim(),
            &finding.message,
            finding.suggested_fix.as_deref().unwrap_or(""),
            confidence(finding.confidence),
            finding.evidence.label(),
            column(finding),
        ))?;
    }
    writer.flush()
}

// Keep table separators and inline-code delimiters structural, even when
// paths, compiler diagnostics or source snippets contain those characters.
fn markdown_cell(value: &str) -> Cow<'_, str> {
    let special = "\\|`";
    let Some(start) = value.find(|ch| special.contains(ch) || display_control(ch)) else {
        return Cow::Borrowed(value);
    };
    let mut escaped = String::with_capacity(value.len());
    escaped.push_str(&value[..start]);
    for ch in value[start..].chars() {
        match ch {
            '\\' | '|' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '`' => escaped.push('\''),
            ch if display_control(ch) => escaped.extend(ch.escape_default()),
            ch => escaped.push(ch),
        }
    }
    Cow::Owned(escaped)
}

// Prose cells must also neutralize Markdown links, emphasis and raw HTML.
fn markdown_prose(value: &str) -> Cow<'_, str> {
    let special = "&<>\\|`*_[]~!";
    let Some(start) = value.find(|ch| special.contains(ch) || display_control(ch)) else {
        return Cow::Borrowed(value);
    };
    let mut escaped = String::with_capacity(value.len());
    escaped.push_str(&value[..start]);
    for ch in value[start..].chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '\\' | '|' | '`' | '*' | '_' | '[' | ']' | '~' | '!' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '\r' => escaped.push_str("\\r"),
            '\n' => escaped.push_str("\\n"),
            ch if display_control(ch) => escaped.extend(ch.escape_default()),
            ch => escaped.push(ch),
        }
    }
    Cow::Owned(escaped)
}

fn markdown_snippet(value: &str) -> Cow<'_, str> {
    let end = value
        .char_indices()
        .nth(60)
        .map_or(value.len(), |(index, _)| index);
    markdown_cell(value[..end].trim())
}

// Markdown displays every finding. A single borrowed index avoids
// separate allocations per pattern while preserving exact group order
// and the input order of findings within each group.
fn markdown_index(findings: &[Finding]) -> io::Result<Vec<&Finding>> {
    let mut index = Vec::new();
    index
        .try_reserve_exact(findings.len())
        .map_err(io::Error::other)?;
    index.extend(findings.iter());
    index.sort_by_key(|finding| group_key(finding));
    Ok(index)
}

pub(crate) fn markdown(
    findings: &[Finding],
    scanned: usize,
    target: &str,
    build_succeeded: Option<bool>,
    ast_failures: &[AstParseFailure],
    output: &mut impl Write,
) -> io::Result<()> {
    let index = markdown_index(findings)?;
    let high = findings
        .iter()
        .filter(|finding| finding.confidence == Confidence::High)
        .count();
    writeln!(
        output,
        "# RusToK Domain Hygiene & Invariant Verification Report\n"
    )?;
    if let Some(success) = build_succeeded {
        writeln!(output, "{}\n", build_status(success))?;
    }
    if !ast_failures.is_empty() {
        for line in ast_status(ast_failures) {
            writeln!(output, "{}", markdown_prose(&line))?;
        }
        writeln!(output)?;
    }
    writeln!(output, "- **Target:** `{}`", markdown_cell(target))?;
    writeln!(output, "- **Files Scanned:** {scanned}")?;
    writeln!(
        output,
        "- **Findings:** {} ({high} high confidence, {} heuristic)\n",
        findings.len(),
        findings.len() - high,
    )?;
    writeln!(output, "## Module Scorecard\n")?;
    writeln!(
        output,
        "| Module | P0 Critical | P1 High | P2 Medium | High confidence | Heuristic |"
    )?;
    writeln!(output, "|---|---|---|---|---|---|")?;
    for (name, values) in scorecard(findings) {
        writeln!(
            output,
            "| `{}` | {} | {} | {} | {} | {} |",
            markdown_cell(name),
            values[0],
            values[1],
            values[2],
            values[3],
            values[4]
        )?;
    }
    writeln!(output, "\n## Discovered Findings by Pattern\n")?;
    for group in index.chunk_by(|a, b| group_key(a) == group_key(b)) {
        let (pattern, impact, name) = group_key(group[0]);
        writeln!(
            output,
            "### `[{}]` {pattern}: {} ({} occurrence(s))\n",
            severity(impact),
            name,
            group.len()
        )?;
        writeln!(
            output,
            "| File | Line | Column | Confidence | Evidence | Snippet | Diagnostic | Recommendation |"
        )?;
        writeln!(output, "|---|---|---|---|---|---|---|---|")?;
        for finding in group {
            let snippet = markdown_snippet(&finding.content);
            let message = markdown_prose(&finding.message);
            let fix = markdown_prose(finding.suggested_fix.as_deref().unwrap_or(""));
            writeln!(
                output,
                "| `{}:{}` | {} | {} | {} | `{}` | `{}` | {} | {} |",
                markdown_cell(&finding.file),
                finding.line,
                finding.line,
                DisplayColumn(column(finding), ""),
                confidence(finding.confidence),
                markdown_cell(finding.evidence.label()),
                snippet,
                message,
                fix
            )?;
        }
        writeln!(output)?;
    }
    writeln!(output, "---")?;
    write!(
        output,
        "Canonical Standards Reference: [`docs/standards/logic-hygiene-patterns.md`](docs/standards/logic-hygiene-patterns.md)"
    )
}

// Format the Git path directly into its destination, including octal
// bytes when quoting is required. No prefixed or quoted path buffer is
// needed, and the existing distinction between plain and quoted paths
// remains unchanged.
struct DiffPath<'a>(&'a str, &'a str);

impl fmt::Display for DiffPath<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (prefix, path) = (self.0, self.1);
        let bytes = prefix.bytes().chain([b'/']).chain(path.bytes());
        if !bytes
            .clone()
            .any(|byte| byte < 32 || byte == b'"' || byte == b'\\')
        {
            return write!(f, "{prefix}/{path}");
        }

        f.write_char('"')?;
        for byte in bytes {
            if (32..127).contains(&byte) && byte != b'"' && byte != b'\\' {
                f.write_char(char::from(byte))?;
            } else {
                write!(f, "\\{byte:03o}")?;
            }
        }
        f.write_char('"')
    }
}

pub(crate) struct PatchPlan<'a> {
    files: Vec<PatchFile<'a>>,
    findings: Vec<&'a Finding>,
}

struct PatchFile<'a> {
    path: &'a str,
    source: &'a str,
    findings: std::ops::Range<usize>,
}

pub(crate) fn prepare_patch<'a>(
    root: &Path,
    findings: &'a [Finding],
    sources: &'a BTreeMap<PathBuf, String>,
    staged: bool,
) -> Result<PatchPlan<'a>, String> {
    // Keep one borrowed suggestion index. Stable file/line sorting
    // preserves the original order of tied locations in each patch.
    let suggestions = findings
        .iter()
        .filter(|finding| finding.suggested_fix.is_some());
    let mut selected = Vec::new();
    selected
        .try_reserve_exact(suggestions.clone().count())
        .map_err(|error| format!("cannot reserve patch suggestions: {error}"))?;
    selected.extend(suggestions);
    selected.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    let file_count = selected.chunk_by(|a, b| a.file == b.file).count();
    let mut prepared = Vec::new();
    prepared
        .try_reserve_exact(file_count)
        .map_err(|error| format!("cannot reserve patch files: {error}"))?;
    let mut start = 0;
    let mut current = PathBuf::new();
    for group in selected.chunk_by(|a, b| a.file == b.file) {
        let file = group[0].file.as_str();
        let path = Path::new(file);
        if path.is_absolute()
            || path.components().any(|part| match part {
                Component::Normal(name) => name.eq_ignore_ascii_case(".git"),
                Component::CurDir => false,
                _ => true,
            })
        {
            return Err(format!(
                "--patch requires safe repository-relative source paths: {file}"
            ));
        }
        // Git refuses patches to symlinks and files below symlinked directories.
        // Staged patches instead apply to index blobs, not the working tree.
        if !staged {
            // Reuse only the path storage, never the component metadata.
            current.clear();
            current.push(root);
            for part in path.components() {
                current.push(part.as_os_str());
                let metadata = fs::symlink_metadata(&current)
                    .map_err(|error| format!("{}: {error}", current.display()))?;
                if metadata.file_type().is_symlink() {
                    return Err(format!(
                        "--patch source is a symbolic link or below one: {file}"
                    ));
                }
            }
        }
        let source = sources
            .get(path)
            .ok_or_else(|| format!("missing patch source: {file}"))?;
        let end = start + group.len();
        prepared.push(PatchFile {
            path: file,
            source,
            findings: start..end,
        });
        start = end;
    }
    Ok(PatchPlan {
        files: prepared,
        findings: selected,
    })
}

// The patch header needs both the physical line count and the existing
// newline convention. Inspect each line once before streaming the patch.
fn patch_line_shape(source: &str) -> (usize, &'static str) {
    let mut count = 0;
    let mut newline = "\n";
    for line in source.split_inclusive('\n') {
        count += 1;
        if newline == "\n" && line.ends_with("\r\n") {
            newline = "\r\n";
        }
    }
    (count, newline)
}

impl PatchPlan<'_> {
    pub(crate) fn write(&self, output: &mut impl Write) -> io::Result<()> {
        for PatchFile {
            path,
            source,
            findings,
        } in &self.files
        {
            let findings = &self.findings[findings.clone()];
            let (original_count, newline) = patch_line_shape(source);
            let lines = source.split_inclusive('\n');
            let lacks_newline = !source.ends_with('\n');
            let new_count = original_count + findings.len() + 1;
            write!(
                output,
                "--- {}\n+++ {}\n@@ -1,{original_count} +1,{new_count} @@\n",
                DiffPath("a", path),
                DiffPath("b", path)
            )?;
            for (index, line) in lines.enumerate() {
                if lacks_newline && index + 1 == original_count {
                    write!(
                        output,
                        "-{line}\n\\ No newline at end of file\n+{line}{newline}"
                    )?;
                } else {
                    write!(output, " {line}")?;
                }
            }
            write!(output, "+{newline}")?;
            for finding in findings {
                write!(
                    output,
                    "+// REMEDIATION ({}, line {}): ",
                    finding.pattern_id, finding.line
                )?;
                for (index, line) in finding
                    .suggested_fix
                    .as_deref()
                    .unwrap_or("")
                    .lines()
                    .enumerate()
                {
                    if index != 0 {
                        output.write_all(b" ")?;
                    }
                    output.write_all(line.as_bytes())?;
                }
                output.write_all(newline.as_bytes())?;
            }
        }
        Ok(())
    }
}

// Preserve the existing distinct workflow command encodings for message
// text and file properties, without allocating intermediate replacements.
fn annotation_escape(value: &str, property: bool) -> Cow<'_, str> {
    let mut escaped = None;
    let mut start = 0;
    for (index, ch) in value.char_indices() {
        let replacement = match (property, ch) {
            (_, '%') => "%25",
            (true, '\r') => "%0D",
            (true, '\n') => "%0A",
            (true, ':') => "%3A",
            (true, ',') => "%2C",
            (false, '\r') => "",
            (false, '\n') => " ",
            _ => continue,
        };
        let output = escaped.get_or_insert_with(|| String::with_capacity(value.len()));
        output.push_str(&value[start..index]);
        output.push_str(replacement);
        start = index + ch.len_utf8();
    }
    if let Some(mut output) = escaped {
        output.push_str(&value[start..]);
        Cow::Owned(output)
    } else {
        Cow::Borrowed(value)
    }
}

pub(crate) fn annotations(
    findings: &[Finding],
    suggestions: bool,
    stdout: &mut impl Write,
) -> io::Result<()> {
    for finding in findings {
        let level =
            if finding.confidence == Confidence::High && finding.severity == Severity::Critical {
                "error"
            } else if finding.severity <= Severity::High {
                "warning"
            } else {
                "notice"
            };
        let message = annotation_escape(&finding.message, false);
        let (fix_prefix, fix) = if suggestions && let Some(fix) = &finding.suggested_fix {
            (" Suggested fix. ", annotation_escape(fix, false))
        } else {
            ("", Cow::Borrowed(""))
        };
        let file = annotation_escape(&finding.file, true);
        let column = DisplayColumn(column(finding), ",col=");
        writeln!(
            stdout,
            "::{level} file={},line={}{column},title={}::[{}] {message}{fix_prefix}{fix} ({})",
            file,
            finding.line,
            finding.pattern_id,
            confidence(finding.confidence),
            finding.evidence.label(),
        )?;
    }
    Ok(())
}

pub(crate) fn output_error(error: impl std::fmt::Display) -> String {
    format!("cannot write stdout: {error}")
}

pub(crate) fn write_buffered(
    root: &Path,
    path: &Path,
    render: impl FnOnce(&mut BufWriter<fs::File>) -> io::Result<()>,
) -> Result<(), String> {
    let target = root.join(path);
    let with_path = |error| format!("{}: {error}", target.display());
    let mut output = BufWriter::new(fs::File::create(&target).map_err(with_path)?);
    render(&mut output)
        .and_then(|()| output.flush())
        .map_err(with_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_columns_preserve_absence_and_format_specific_prefixes() {
        let finding = |line, evidence| Finding {
            pattern_id: "P-FIXTURE",
            rule_name: "Fixture",
            severity: Severity::High,
            confidence: Confidence::High,
            file: "source.rs".to_owned(),
            line,
            content: "fixture".to_owned(),
            message: "review".to_owned(),
            suggested_fix: None,
            evidence,
        };
        let findings = [
            finding(1, Evidence::Lexical),
            finding(
                2,
                Evidence::Clippy {
                    code: "clippy::fixture".to_owned(),
                    column: usize::MAX,
                },
            ),
        ];
        let maximum = usize::MAX;
        let mut output = Vec::new();
        print(&findings, 1, "fixture", false, false, false, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("source.rs:1 [high]"));
        let present = format!("source.rs:2:{maximum} [high]");
        assert!(text.contains(&present));

        let mut output = Vec::new();
        markdown(&findings, 1, "fixture", None, &[], &mut output).unwrap();
        let markdown = String::from_utf8(output).unwrap();
        assert!(markdown.contains("| `source.rs:1` | 1 |  | high |"));
        let present = format!("| `source.rs:2` | 2 | {maximum} | high |");
        assert!(markdown.contains(&present));

        let mut output = Vec::new();
        annotations(&findings, false, &mut output).unwrap();
        let annotations = String::from_utf8(output).unwrap();
        assert!(annotations.contains("file=source.rs,line=1,title=P-FIXTURE"));
        let present = format!("file=source.rs,line=2,col={maximum},title=P-FIXTURE");
        assert!(annotations.contains(&present));
    }

    #[test]
    fn patch_line_shape_preserves_physical_counts_and_newline_choice() {
        for (source, expected) in [
            ("", (0, "\n")),
            ("x", (1, "\n")),
            ("\n", (1, "\n")),
            ("\r", (1, "\n")),
            ("x\r", (1, "\n")),
            ("x\n\n", (2, "\n")),
            ("x\r\ny", (2, "\r\n")),
            ("x\ny\r\nz\n", (3, "\r\n")),
            ("\r\n\r\n", (2, "\r\n")),
            ("日本語\n🦀", (2, "\n")),
        ] {
            assert_eq!(patch_line_shape(source), expected, "{source:?}");
        }
    }

    #[test]
    fn patch_groups_share_index_and_preserve_interleaved_same_line_order() {
        let finding = |file: &str, line, fix: Option<&str>| Finding {
            pattern_id: "P-TEST",
            rule_name: "Test",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            file: file.to_owned(),
            line,
            content: String::new(),
            message: String::new(),
            suggested_fix: fix.map(str::to_owned),
            evidence: Evidence::Ast,
        };
        let findings = [
            finding("z.rs", 1, Some("z")),
            finding("a.rs", 2, Some("second")),
            finding("a.rs", 1, Some("first A")),
            finding("ignored.rs", 1, None),
            finding("a.rs", 1, Some("first B")),
        ];
        let sources = BTreeMap::from([
            (PathBuf::from("a.rs"), "first\nsecond\n".to_owned()),
            (PathBuf::from("z.rs"), "third\n".to_owned()),
        ]);
        let patch = prepare_patch(Path::new("."), &findings, &sources, true).unwrap();
        assert_eq!(patch.findings.len(), 4);
        assert_eq!(patch.files.len(), 2);
        assert_eq!(patch.files[0].findings, 0..3);
        assert_eq!(patch.files[1].findings, 3..4);
        let mut output = Vec::new();
        patch.write(&mut output).unwrap();
        let expected = concat!(
            "--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,6 @@\n",
            " first\n second\n+\n",
            "+// REMEDIATION (P-TEST, line 1): first A\n",
            "+// REMEDIATION (P-TEST, line 1): first B\n",
            "+// REMEDIATION (P-TEST, line 2): second\n",
            "--- a/z.rs\n+++ b/z.rs\n@@ -1,1 +1,3 @@\n",
            " third\n+\n",
            "+// REMEDIATION (P-TEST, line 1): z\n",
        );
        assert_eq!(output, expected.as_bytes());
    }

    #[test]
    fn working_patch_preflight_reuses_path_across_distinct_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let names = ["long/nested/a.rs", "z.rs"];
        fs::create_dir_all(root.join("long/nested")).unwrap();
        let findings = names.map(|file| Finding {
            pattern_id: "P-FIXTURE",
            rule_name: "Fixture",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            file: file.to_owned(),
            line: 1,
            content: String::new(),
            message: String::new(),
            suggested_fix: Some("review".to_owned()),
            evidence: Evidence::Ast,
        });
        let sources: BTreeMap<_, _> = names
            .into_iter()
            .map(|file| {
                let content = "fn clean() {}\n";
                fs::write(root.join(file), content).unwrap();
                (PathBuf::from(file), content.to_owned())
            })
            .collect();
        let patch = prepare_patch(root, &findings, &sources, false).unwrap();
        let mut output = Vec::new();
        patch.write(&mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("--- a/long/nested/a.rs\n+++ b/long/nested/a.rs\n"));
        assert!(text.contains("--- a/z.rs\n+++ b/z.rs\n"));

        fs::remove_file(root.join("z.rs")).unwrap();
        let error = prepare_patch(root, &findings, &sources, false)
            .err()
            .unwrap();
        assert!(error.starts_with(&format!("{}:", root.join("z.rs").display())));
        assert!(prepare_patch(root, &findings, &sources, true).is_ok());
    }

    #[test]
    fn patch_path_formatter_preserves_plain_and_octal_quoted_bytes() {
        for (path, expected) in [
            ("normal file.rs", "a/normal file.rs"),
            ("日本語.rs", "a/日本語.rs"),
            ("é\t\".rs", r#""a/\303\251\011\042.rs""#),
            ("back\\slash.rs", r#""a/back\134slash.rs""#),
            ("line\nbreak.rs", r#""a/line\012break.rs""#),
            ("🦀\r.rs", r#""a/\360\237\246\200\015.rs""#),
        ] {
            assert_eq!(DiffPath("a", path).to_string(), expected);
        }
        assert_eq!(DiffPath("b", "normal.rs").to_string(), "b/normal.rs");
    }

    #[test]
    fn markdown_index_preserves_group_order_and_original_tied_rows() {
        let finding = |pattern_id, severity, rule_name, line| Finding {
            pattern_id,
            rule_name,
            severity,
            confidence: Confidence::High,
            file: "source.rs".to_owned(),
            line,
            content: "fixture".to_owned(),
            message: "review".to_owned(),
            suggested_fix: None,
            evidence: Evidence::Lexical,
        };
        let findings = [
            finding("P-B", Severity::High, "B", 5),
            finding("P-A", Severity::Medium, "Z", 3),
            finding("P-A", Severity::High, "X", 2),
            finding("P-A", Severity::Medium, "A", 6),
            finding("P-A", Severity::Medium, "Z", 1),
        ];
        let expected: Vec<_> = groups(&findings, usize::MAX)
            .into_values()
            .flat_map(|group| group.examples)
            .collect();
        let index = markdown_index(&findings).unwrap();
        assert_eq!(index.len(), expected.len());
        assert_eq!(index.capacity(), findings.len());
        for (actual, reference) in index.iter().zip(expected) {
            assert!(std::ptr::eq(*actual, reference));
        }

        let mut output = Vec::new();
        markdown(&findings, 1, "fixture", None, &[], &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let locations: Vec<_> = text
            .lines()
            .filter_map(|line| line.strip_prefix("| `source.rs:"))
            .map(|location| location.split_once('`').unwrap().0)
            .collect();
        assert_eq!(locations, ["2", "6", "3", "1", "5"]);
        assert!(text.contains("P-A: Z (2 occurrence(s))"));
        assert!(markdown_index(&[]).unwrap().is_empty());
    }

    #[test]
    fn scorecard_groups_consecutive_files_and_preserves_rank_order() {
        let findings: Vec<_> = [
            ("modules/beta/a.rs", Severity::Critical, Confidence::High),
            ("modules/beta/a.rs", Severity::Medium, Confidence::High),
            ("crates/libs/alpha/a.rs", Severity::High, Confidence::High),
            ("crates/tools/delta/a.rs", Severity::High, Confidence::High),
            ("crates/libs/alpha/a.rs", Severity::High, Confidence::High),
            ("crates/tools/delta/b.rs", Severity::High, Confidence::High),
            ("src/main.rs", Severity::Medium, Confidence::High),
            ("apps/gamma/a.rs", Severity::Critical, Confidence::Heuristic),
        ]
        .into_iter()
        .map(|(file, severity, confidence)| Finding {
            pattern_id: "P-FIXTURE",
            rule_name: "Fixture",
            severity,
            confidence,
            file: file.to_owned(),
            line: 1,
            content: "fixture".to_owned(),
            message: "review fixture".to_owned(),
            suggested_fix: None,
            evidence: Evidence::Lexical,
        })
        .collect();
        assert_eq!(
            scorecard(&findings),
            [
                ("beta", [1, 0, 1, 2, 0]),
                ("alpha", [0, 2, 0, 2, 0]),
                ("delta", [0, 2, 0, 2, 0]),
                ("root", [0, 0, 1, 1, 0]),
                ("gamma", [1, 0, 0, 0, 1]),
            ]
        );
        let mut reversed = findings;
        reversed.reverse();
        assert_eq!(
            scorecard(&reversed),
            [
                ("beta", [1, 0, 1, 2, 0]),
                ("alpha", [0, 2, 0, 2, 0]),
                ("delta", [0, 2, 0, 2, 0]),
                ("root", [0, 0, 1, 1, 0]),
                ("gamma", [1, 0, 0, 0, 1]),
            ]
        );
        assert!(scorecard(&[]).is_empty());
    }

    #[test]
    fn text_groups_retain_only_displayed_examples_and_exact_counts() {
        let findings: Vec<_> = (1..=13)
            .map(|line| Finding {
                pattern_id: "P-FIXTURE",
                rule_name: "Fixture",
                severity: Severity::High,
                confidence: Confidence::High,
                file: "source.rs".to_owned(),
                line,
                content: "fixture".to_owned(),
                message: "review fixture".to_owned(),
                suggested_fix: None,
                evidence: Evidence::Lexical,
            })
            .collect();
        let key = ("P-FIXTURE", Severity::High, "Fixture");
        let text_groups = groups(&findings, TEXT_GROUP_EXAMPLES);
        assert_eq!(text_groups[&key].count, 13);
        assert_eq!(text_groups[&key].examples.len(), TEXT_GROUP_EXAMPLES);
        assert_eq!(text_groups[&key].examples[0].line, 1);
        assert_eq!(text_groups[&key].examples[9].line, 10);

        let mut output = Vec::new();
        print(&findings, 1, "fixture", false, false, false, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("(13 occurrence(s))"));
        assert!(text.contains("source.rs:10 [high]"));
        assert!(!text.contains("source.rs:11 [high]"));
        assert!(text.contains("... and 3 more occurrences omitted."));

        let mut output = Vec::new();
        markdown(&findings, 1, "fixture", None, &[], &mut output).unwrap();
        let markdown = String::from_utf8(output).unwrap();
        assert!(markdown.contains("(13 occurrence(s))"));
        assert_eq!(markdown.matches("| `source.rs:").count(), 13);
        assert!(markdown.contains("`source.rs:13`"));

        // Interleaved keys remain separate by pattern, severity and rule
        // name. Subsequent runs fill only the remaining example slots.
        drop(text_groups);
        let mut mixed = findings;
        for index in [2, 3, 11] {
            mixed[index].severity = Severity::Medium;
        }
        mixed[5].rule_name = "Other";
        mixed[7].pattern_id = "P-OTHER";
        let limited = groups(&mixed, 3);
        assert_eq!(limited[&key].count, 8);
        let lines = |group: &FindingGroup<'_>| {
            group
                .examples
                .iter()
                .map(|item| item.line)
                .collect::<Vec<_>>()
        };
        assert_eq!(lines(&limited[&key]), [1, 2, 5]);
        let medium = ("P-FIXTURE", Severity::Medium, "Fixture");
        assert_eq!(limited[&medium].count, 3);
        assert_eq!(lines(&limited[&medium]), [3, 4, 12]);
        assert_eq!(limited.len(), 4);
        let empty = groups(&mixed, 0);
        assert_eq!(empty[&key].count, 8);
        assert!(empty.values().all(|group| group.examples.is_empty()));
        assert!(groups(&[], 3).is_empty());
    }

    #[test]
    fn ast_status_iterates_all_failures_in_original_order() {
        assert!(ast_status(&[]).next().is_none());
        let mut failures = [
            AstParseFailure {
                file: "old.rs".to_owned(),
                baseline: true,
                lexical_skipped: false,
                message: "line 1: parse failed".to_owned(),
            },
            AstParseFailure {
                file: "new\nfile.rs".to_owned(),
                baseline: false,
                lexical_skipped: false,
                message: "line 2: unexpected token".to_owned(),
            },
        ];
        assert_eq!(
            ast_status(&failures).collect::<Vec<_>>(),
            [
                "AST coverage incomplete: 2 file version(s) could not be parsed; lexical checks continued.",
                r#"- baseline "old.rs": "line 1: parse failed""#,
                r#"- current "new\nfile.rs": "line 2: unexpected token""#,
            ]
        );

        failures[1].lexical_skipped = true;
        failures[1].message = "source exceeds limit".to_owned();
        let mut lines = ast_status(&failures);
        assert_eq!(
            lines.next().as_deref(),
            Some(
                "AST coverage incomplete: 2 file version(s) could not be analyzed; lexical checks continued only for admitted source."
            )
        );
        assert_eq!(
            lines.next().as_deref(),
            Some(r#"- baseline "old.rs": "line 1: parse failed""#)
        );
        assert_eq!(
            lines.next().as_deref(),
            Some(r#"- current "new\nfile.rs": "source exceeds limit""#)
        );
        assert!(lines.next().is_none());
    }

    #[test]
    fn human_report_values_escape_controls() {
        let raw = "日本語\t\u{2028}\u{202e}\u{001b}";
        let expected = r"日本語\t\u{2028}\u{202e}\u{1b}";
        assert_eq!(text_value(raw), expected);
        assert_eq!(markdown_cell(raw), expected);
        assert_eq!(markdown_prose(raw), expected);
        assert!(matches!(text_value("日本語"), Cow::Borrowed(_)));
        assert!(matches!(text_value(""), Cow::Borrowed(_)));
        assert_eq!(text_value("\n日本語"), r"\n日本語");
        assert_eq!(text_value("日本語\u{2069}"), r"日本語\u{2069}");
        let prefix = "日本語\\|".repeat(128);
        let raw = format!("{prefix}\u{202e}尾\t");
        let expected = format!(r"{prefix}\u{{202e}}尾\t");
        assert_eq!(text_value(&raw), expected);
        assert_eq!(markdown_cell("a|b"), r"a\|b");
        assert_eq!(markdown_prose("<a>"), "&lt;a&gt;");
    }

    #[test]
    fn markdown_borrows_plain_values_and_truncates_snippets_at_character_boundaries() {
        assert!(matches!(markdown_cell("日本語/plain.rs"), Cow::Borrowed(_)));
        assert!(matches!(
            markdown_prose("plain text 日本語"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(markdown_cell("plain|cell"), Cow::Owned(_)));
        assert!(matches!(markdown_prose("plain & text"), Cow::Owned(_)));
        assert_eq!(markdown_cell("日本語|a`"), "日本語\\|a'");
        assert_eq!(markdown_prose("日本語 [a] &"), "日本語 \\[a\\] &amp;");
        assert_eq!(markdown_prose("prefix\nsuffix"), r"prefix\nsuffix");

        let prefix = "日".repeat(60);
        let long = format!("{prefix}|not included");
        assert!(matches!(markdown_snippet(&long), Cow::Borrowed(_)));
        assert_eq!(markdown_snippet(&long), prefix.as_str());

        let short = "  日本語|a  ";
        assert_eq!(markdown_snippet(short), "日本語\\|a");
        let escaped = format!("{}|ignored", "日".repeat(59));
        let expected = format!("{}\\|", "日".repeat(59));
        assert_eq!(markdown_snippet(&escaped), expected.as_str());
    }

    #[test]
    fn annotations_escape_values_in_one_pass_and_preserve_suggestions() {
        let plain_file = annotation_escape("ordinary.rs", true);
        let plain_message = annotation_escape("plain text", false);
        assert!(matches!(plain_file, Cow::Borrowed(_)));
        assert!(matches!(plain_message, Cow::Borrowed(_)));
        let file = "日本語:%0A,\r\n.rs";
        assert_eq!(annotation_escape(file, true), "日本語%3A%250A%2C%0D%0A.rs");
        assert_eq!(annotation_escape("a%0A\r\nb", false), "a%250A b");
        let finding = Finding {
            pattern_id: "P-FIXTURE",
            rule_name: "Fixture",
            severity: Severity::High,
            confidence: Confidence::High,
            file: file.to_owned(),
            line: 2,
            content: "fixture".to_owned(),
            message: "a%0A\r\nb".to_owned(),
            suggested_fix: Some("fix\r\nx%".to_owned()),
            evidence: Evidence::Clippy {
                code: "clippy::fixture".to_owned(),
                column: 3,
            },
        };
        let label = finding.evidence.label();
        for (suggestions, fix) in [(false, ""), (true, " Suggested fix. fix x%25")] {
            let mut output = Vec::new();
            annotations(std::slice::from_ref(&finding), suggestions, &mut output).unwrap();
            let expected = format!(
                "::warning file=日本語%3A%250A%2C%0D%0A.rs,line=2,col=3,title=P-FIXTURE::[high] a%250A b{fix} ({label})\n"
            );
            assert_eq!(String::from_utf8(output).unwrap(), expected);
        }
    }

    #[test]
    fn csv_numeric_fields_preserve_existing_record_bytes() {
        let findings = [
            Finding {
                pattern_id: "P-FIXTURE",
                rule_name: "Fixture",
                severity: Severity::High,
                confidence: Confidence::High,
                file: "日本語,\"name\".rs".to_owned(),
                line: 1,
                content: "  fixture  ".to_owned(),
                message: "review,\nnext".to_owned(),
                suggested_fix: None,
                evidence: Evidence::Lexical,
            },
            Finding {
                pattern_id: "P-FIXTURE",
                rule_name: "Fixture",
                severity: Severity::Medium,
                confidence: Confidence::Heuristic,
                file: "compiler.rs".to_owned(),
                line: usize::MAX,
                content: "fixture".to_owned(),
                message: "review".to_owned(),
                suggested_fix: Some("fix \"quoted\"".to_owned()),
                evidence: Evidence::Clippy {
                    code: "clippy::fixture".to_owned(),
                    column: usize::MAX,
                },
            },
        ];
        let mut actual = Vec::new();
        csv(&findings, &mut actual).unwrap();

        let mut expected = Vec::new();
        csv(&[], &mut expected).unwrap();
        let mut writer = csv::Writer::from_writer(&mut expected);
        writer
            .write_record([
                "P-FIXTURE",
                "Fixture",
                "P1-HIGH",
                "日本語,\"name\".rs",
                "1",
                "fixture",
                "review,\nnext",
                "",
                "high",
                findings[0].evidence.label(),
                "",
            ])
            .unwrap();
        let maximum = usize::MAX.to_string();
        writer
            .write_record([
                "P-FIXTURE",
                "Fixture",
                "P2-MEDIUM",
                "compiler.rs",
                &maximum,
                "fixture",
                "review",
                "fix \"quoted\"",
                "heuristic",
                findings[1].evidence.label(),
                &maximum,
            ])
            .unwrap();
        writer.flush().unwrap();
        drop(writer);
        assert_eq!(actual, expected);
    }

    #[test]
    fn csv_preserves_the_empty_header_and_reports_flush_errors() {
        #[derive(Default)]
        struct Sink {
            content: Vec<u8>,
            fail_flush: bool,
        }

        impl Write for Sink {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.content.write(data)
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.fail_flush {
                    Err(io::Error::other("CSV fixture flush failed"))
                } else {
                    Ok(())
                }
            }
        }

        let header = b"pattern_id,rule_name,severity,file,line,snippet,message,suggested_fix,confidence,evidence,column\n";
        let mut output = Sink::default();
        csv(&[], &mut output).unwrap();
        assert_eq!(output.content, header);

        let mut output = Sink {
            fail_flush: true,
            ..Sink::default()
        };
        let failure = csv(&[], &mut output).unwrap_err();
        assert_eq!(failure.to_string(), "CSV fixture flush failed");
        assert_eq!(output.content, header);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn buffered_report_propagates_final_flush_failure() {
        let path = Path::new("/dev/full");
        let failure = write_buffered(Path::new("/"), path, |output| {
            markdown(&[], 0, "flush fixture", None, &[], output)
        })
        .unwrap_err();
        assert!(failure.starts_with("/dev/full: "), "{failure}");
    }
}
