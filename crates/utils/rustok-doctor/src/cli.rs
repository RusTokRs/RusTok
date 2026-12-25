use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, mpsc};

use crate::{
    Confidence, Finding, Severity,
    compiler::CargoDiagnostics,
    discovery,
    hygiene::{ScanFailure, scan_crate_source_with_status},
    parse_dev_only_crates, report,
};

#[derive(Default)]
struct Options {
    hotspots: bool,
    security: bool,
    top: Option<usize>,
    crate_names: Option<String>,
    path: Option<PathBuf>,
    all: bool,
    all_modules: bool,
    staged: bool,
    changed: bool,
    diff: Option<String>,
    only_new: bool,
    include_contract_review: bool,
    summary_only: bool,
    strict: bool,
    severity: Option<Severity>,
    confidence: Option<Confidence>,
    json: bool,
    suggest_fixes: bool,
    markdown: Option<PathBuf>,
    csv: Option<PathBuf>,
    patch: Option<PathBuf>,
    annotations: bool,
    fail_on: Option<Severity>,
    ignored: BTreeSet<String>,
    selected_rules: BTreeSet<String>,
    threads: Option<usize>,
    cargo_diagnostics: Option<PathBuf>,
}

fn usage(stdout: &mut impl Write) -> std::io::Result<()> {
    writeln!(
        stdout,
        "Usage: cargo xtask doctor coverage [--security] [--json]"
    )?;
    crate::hygiene::pagination_preview::usage(stdout)?;
    writeln!(
        stdout,
        "Usage: cargo xtask doctor hotspots [--crate NAME | --path PATH | --all-modules | --all | --staged | --changed | --diff REF] [--top N] [--json]"
    )?;
    writeln!(
        stdout,
        "Usage: cargo xtask doctor hygiene [--crate NAME | --path PATH | --all-modules | --all | --staged | --changed | --diff REF]"
    )?;
    writeln!(
        stdout,
        "  [--severity P0|P1|P2] [--confidence high|heuristic] [--strict | --fail-on P0|P1|P2] [--rule IDS | --ignore-rule IDS]"
    )?;
    writeln!(
        stdout,
        "  [--json] [--summary-only] [--suggest-fixes] [--csv FILE]"
    )?;
    writeln!(
        stdout,
        "  [--markdown-report FILE] [--patch FILE] [--github-annotations] [--threads N]"
    )?;
    writeln!(
        stdout,
        "  [--cargo-diagnostics FILE] [--only-new with --diff REF or --changed]"
    )?;
    writeln!(
        stdout,
        "  Selecting a compiler rule with --rule requires --cargo-diagnostics FILE."
    )?;
    writeln!(
        stdout,
        "  [--include-contract-review (advisory reports only; not a gate)]"
    )?;
    writeln!(
        stdout,
        "Usage: cargo xtask doctor security [same hygiene selectors and severity/confidence filters] [--strict | --fail-on P0|P1|P2]"
    )?;
    writeln!(
        stdout,
        "  [--json] [--summary-only] [--csv FILE] [--markdown-report FILE] [--rule IDS | --ignore-rule IDS]"
    )?;
    writeln!(
        stdout,
        "  [--threads N] [--cargo-diagnostics FILE] [--only-new with --diff REF or --changed]"
    )?;
    writeln!(
        stdout,
        "  Security includes classified contract advisories; gates only high-confidence code-quality rules."
    )?;
    writeln!(
        stdout,
        "  Security output omits source snippets and dynamic details; patches, annotations and suggestions are unavailable."
    )?;
    Ok(())
}

fn parse(args: &[String], stdout: &mut impl Write) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut seen = BTreeSet::new();
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        if !seen.insert(argument.as_str()) {
            return Err(format!("duplicate argument: {argument}"));
        }
        let mut value = || {
            args.next()
                .filter(|value| !value.trim().is_empty() && !value.starts_with('-'))
                .cloned()
                .ok_or_else(|| format!("{argument} requires a value"))
        };
        match argument.as_str() {
            "hygiene" | "hotspots" | "security" => {
                if ["hygiene", "hotspots", "security"]
                    .iter()
                    .filter(|name| seen.contains(**name))
                    .count()
                    > 1
                {
                    return Err(if seen.contains("security") {
                        "hygiene, hotspots and security are mutually exclusive"
                    } else {
                        "hygiene and hotspots are mutually exclusive"
                    }
                    .to_owned());
                }
                options.hotspots = argument == "hotspots";
                options.security = argument == "security";
            }
            "--help" | "-h" => {
                usage(stdout).map_err(report::output_error)?;
                return Ok(None);
            }
            "--crate" => options.crate_names = Some(value()?),
            "--path" => options.path = Some(value()?.into()),
            "--all" => options.all = true,
            "--all-modules" => options.all_modules = true,
            "--staged" => options.staged = true,
            "--changed" => options.changed = true,
            "--diff" => options.diff = Some(value()?),
            "--only-new" => options.only_new = true,
            "--include-contract-review" => options.include_contract_review = true,
            "--summary-only" => options.summary_only = true,
            "--strict" => options.strict = true,
            "--severity" => options.severity = Some(parse_severity(&value()?)?),
            "--confidence" => {
                options.confidence = Some(match value()?.as_str() {
                    "high" => Confidence::High,
                    "heuristic" => Confidence::Heuristic,
                    other => return Err(format!("invalid confidence: {other}")),
                });
            }
            "--json" => options.json = true,
            "--suggest-fixes" => options.suggest_fixes = true,
            "--markdown-report" => options.markdown = Some(value()?.into()),
            "--csv" => options.csv = Some(value()?.into()),
            "--patch" => options.patch = Some(value()?.into()),
            "--github-annotations" => options.annotations = true,
            "--fail-on" => options.fail_on = Some(parse_severity(&value()?)?),
            "--cargo-diagnostics" => options.cargo_diagnostics = Some(value()?.into()),
            "--rule" => {
                for rule in value()?.split(',').map(str::trim) {
                    if rule.is_empty() {
                        return Err("--rule requires comma-separated pattern IDs".to_owned());
                    }
                    if !crate::catalog::executable_rule(rule) {
                        return Err(format!("--rule: no executable Doctor rule with ID {rule}"));
                    }
                    options.selected_rules.insert(rule.to_owned());
                }
            }
            "--ignore-rule" => {
                for rule in value()?.split(',').map(str::trim) {
                    if rule.is_empty() {
                        return Err("--ignore-rule requires comma-separated pattern IDs".to_owned());
                    }
                    options.ignored.insert(rule.to_owned());
                }
            }
            "--threads" => {
                options.threads = Some(
                    value()?
                        .parse()
                        .map_err(|_| "threads must be a positive integer".to_owned())?,
                )
            }
            "--top" => {
                options.top = Some(
                    value()?
                        .parse()
                        .map_err(|_| "top must be a positive integer".to_owned())?,
                )
            }
            _ => return Err(format!("unknown argument: {argument}")),
        }
    }
    let selections = [
        options.crate_names.is_some(),
        options.path.is_some(),
        options.all,
        options.all_modules,
        options.staged,
        options.changed,
        options.diff.is_some(),
    ];
    if selections.into_iter().filter(|selected| *selected).count() > 1 {
        return Err("target options are mutually exclusive: choose one of --crate, --path, --all, --all-modules, --staged, --changed, or --diff".to_owned());
    }
    if options.strict && options.fail_on.is_some() {
        return Err("--strict and --fail-on are mutually exclusive".to_owned());
    }
    let gate = if options.strict {
        Some(Severity::Medium)
    } else {
        options.fail_on
    };
    if options.security && (options.patch.is_some() || options.annotations || options.suggest_fixes)
    {
        return Err("security reports omit source evidence and cannot use --patch, --github-annotations, or --suggest-fixes".to_owned());
    }
    if options.include_contract_review
        && (gate.is_some()
            || options.patch.is_some()
            || options.annotations
            || options.suggest_fixes)
    {
        return Err("--include-contract-review is advisory only; incompatible with --strict, --fail-on, --patch, --github-annotations, or --suggest-fixes".to_owned());
    }
    if !options.selected_rules.is_empty() {
        if gate.is_some() || options.patch.is_some() || options.annotations {
            return Err("--rule is for focused reports; incompatible with --strict, --fail-on, --patch, or --github-annotations".to_owned());
        }
        if !options.ignored.is_empty() {
            return Err("--rule and --ignore-rule are mutually exclusive".to_owned());
        }
        if options.security
            && let Some(id) = options
                .selected_rules
                .iter()
                .find(|id| crate::catalog::security_family(id).is_none())
        {
            return Err(format!("--rule {id} is not classified for security review"));
        }
        if !options.security
            && !options.include_contract_review
            && let Some(id) = options
                .selected_rules
                .iter()
                .find(|id| !crate::catalog::code_quality_rule(id))
        {
            return Err(format!("--rule {id} requires --include-contract-review"));
        }
    }
    if let Some(gate) = gate {
        if options.severity.is_some_and(|limit| limit < gate) {
            return Err(
                "--severity must include every severity covered by --strict or --fail-on"
                    .to_owned(),
            );
        }
        if options.confidence == Some(Confidence::Heuristic) {
            return Err(
                "--confidence heuristic cannot be combined with --strict or --fail-on".to_owned(),
            );
        }
    }
    if options.threads == Some(0) {
        return Err("threads must be a positive integer".to_owned());
    }
    if options.top == Some(0) || (options.top.is_some() && !options.hotspots) {
        return Err("--top requires hotspots and a positive integer".to_owned());
    }
    if options.hotspots
        && (options.include_contract_review
            || options.strict
            || options.severity.is_some()
            || options.confidence.is_some()
            || options.fail_on.is_some()
            || options.summary_only
            || options.suggest_fixes
            || options.csv.is_some()
            || options.markdown.is_some()
            || options.patch.is_some()
            || options.annotations
            || options.cargo_diagnostics.is_some()
            || !options.ignored.is_empty()
            || !options.selected_rules.is_empty()
            || options.threads.is_some())
    {
        return Err("hotspots accepts selection, --top and --json options".to_owned());
    }
    if options.only_new && (options.hotspots || !(options.changed || options.diff.is_some())) {
        return Err(
            "--only-new requires hygiene or security with --diff REF or --changed".to_owned(),
        );
    }
    if options.only_new && options.cargo_diagnostics.is_some() {
        return Err(
            "--only-new compares source findings; --cargo-diagnostics has no baseline capture"
                .to_owned(),
        );
    }
    if options.json && options.annotations {
        return Err("--json and --github-annotations cannot be combined".to_owned());
    }
    if options.staged && options.cargo_diagnostics.is_some() {
        return Err(
            "--cargo-diagnostics uses working-tree evidence and cannot be combined with --staged"
                .to_owned(),
        );
    }
    if options.cargo_diagnostics.is_none() && !options.selected_rules.is_empty() {
        let compiler_rules: Vec<_> = options
            .selected_rules
            .iter()
            .map(String::as_str)
            .filter(|id| crate::catalog::compiler_rule(id))
            .collect();
        if !compiler_rules.is_empty() {
            let ids = compiler_rules.join(", ");
            return Err(if options.staged || options.only_new {
                format!(
                    "--rule {ids}: compiler rules cannot be selected with --staged or --only-new; use a working-tree report with --cargo-diagnostics FILE"
                )
            } else {
                format!(
                    "--rule {ids}: compiler rules require --cargo-diagnostics FILE; no compiler diagnostics were supplied"
                )
            });
        }
    }
    Ok(Some(options))
}

fn root() -> Result<PathBuf, String> {
    let cwd = env::current_dir().map_err(|error| error.to_string())?;
    Ok(discovery::git_root(&cwd)?.unwrap_or(cwd))
}

fn targets(root: &Path, options: &Options) -> Result<(Vec<discovery::Target>, String), String> {
    if options.staged {
        return Ok((
            discovery::staged(root, !options.hotspots)?,
            "git staged files".to_owned(),
        ));
    }
    let changed = if options.hotspots {
        discovery::changed
    } else {
        discovery::changed_hygiene
    };
    if options.changed {
        return Ok((
            changed(root, None)?,
            "working tree modified files".to_owned(),
        ));
    }
    if let Some(reference) = &options.diff {
        return Ok((
            changed(root, Some(reference))?,
            format!("git diff against {reference}"),
        ));
    }
    let mut files = discovery::PathSelection::default();
    let description;
    if let Some(names) = &options.crate_names {
        for path in discovery::crates(root, names)? {
            discovery::walk(root, &path, &mut files)?;
        }
        description = format!("crates: {names}");
    } else if let Some(path) = &options.path {
        let selected = root.join(path);
        if !selected.exists() {
            return Err(format!("Path does not exist: {}", selected.display()));
        }
        discovery::walk(root, &selected, &mut files)?;
        description = format!("path: {}", path.display());
    } else if options.all {
        for name in ["crates", "apps", "ops", "xtask"] {
            let path = root.join(name);
            if path.exists() {
                discovery::walk(root, &path, &mut files)?;
            }
        }
        description = "workspace (crates, apps, ops, and xtask)".to_owned();
    } else if options.all_modules {
        discovery::walk(root, &root.join("crates/modules"), &mut files)?;
        description = "crates/modules (all)".to_owned();
    } else {
        let cwd = env::current_dir().map_err(|error| error.to_string())?;
        if cwd == root {
            discovery::walk(root, &root.join("crates/modules"), &mut files)?;
            description = "crates/modules (default)".to_owned();
        } else {
            discovery::walk(root, &cwd, &mut files)?;
            description = format!(
                "directory: {}",
                cwd.strip_prefix(root).unwrap_or(&cwd).display()
            );
        }
    }
    Ok((files.into_targets(), description))
}

// A per-manifest input cap does not bound the dependency contexts retained
// across a selection. Account their owned paths, dependency slots and names
// before retaining them, including temporary negative lookup entries.
const MAX_MANIFEST_CONTEXT_BYTES: usize = 32 * 1024 * 1024;

struct ManifestContextBudget {
    limit: usize,
    remaining: usize,
}

impl ManifestContextBudget {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            remaining: limit,
        }
    }

    fn reserve(&mut self, path: &Path, bytes: usize) -> Result<(), String> {
        let remaining = self.remaining.checked_sub(bytes).ok_or_else(|| {
            format!(
                "{}: manifest context exceeds {} byte budget",
                path.display(),
                self.limit
            )
        })?;
        self.remaining = remaining;
        Ok(())
    }
}

fn manifest_context_bytes(directory: &Path, dependencies: &BTreeSet<String>) -> usize {
    let entry = std::mem::size_of::<(PathBuf, BTreeSet<String>)>();
    dependencies.iter().fold(
        entry.saturating_add(directory.as_os_str().len()),
        |bytes, dependency| {
            bytes
                .saturating_add(std::mem::size_of::<String>())
                .saturating_add(dependency.capacity())
        },
    )
}

fn load_dev_only_crates_by_manifest<'a>(
    root: &Path,
    targets: impl IntoIterator<Item = &'a discovery::Target>,
    manifest_blobs: Option<&BTreeMap<PathBuf, discovery::Target>>,
    budget: &mut ManifestContextBudget,
) -> Result<BTreeMap<PathBuf, BTreeSet<String>>, String> {
    // A Git manifest snapshot is a complete index of relevant manifests;
    // its absent entries need neither filesystem I/O nor negative caching.
    if manifest_blobs.is_some_and(BTreeMap::is_empty) {
        return Ok(BTreeMap::new());
    }
    let mut reader = discovery::SourceReader::new(root);
    // Retain successful contexts by their directory, so repeated lookups
    // can use borrowed ancestor paths without constructing Cargo.toml names.
    let mut manifests = BTreeMap::new();
    // Every directory is already a slice of an admitted target path. Keep
    // borrowed keys during loading rather than cloning a Cargo.toml path
    // for every absent ancestor (quadratic bytes with directory depth).
    let mut absent = BTreeSet::<&Path>::new();
    let mut absent_bytes = 0;
    let result = (|| -> Result<(), String> {
        // The lookup path is temporary. Retain one reusable allocation
        // for all currently uncached directories in this snapshot.
        let mut path = PathBuf::new();
        for target in targets {
            let mut dir = target.path.parent();
            while let Some(current) = dir {
                if absent.contains(current) {
                    dir = current.parent();
                    continue;
                }
                if manifests.contains_key(current) {
                    break;
                }
                path.clear();
                path.push(current);
                path.push("Cargo.toml");
                let content = match manifest_blobs {
                    Some(tree) => tree
                        .get(&path)
                        .map(|manifest| reader.read(manifest))
                        .transpose()?,
                    None => reader.read_working_manifest(&path)?,
                };
                if let Some(content) = content {
                    let dev_only = parse_dev_only_crates(&content)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                    budget.reserve(&path, manifest_context_bytes(current, &dev_only))?;
                    manifests.insert(current.to_path_buf(), dev_only);
                    break;
                }
                // Only working-tree absence costs a filesystem lookup.
                // The staged/baseline map already proves absence without
                // accumulating cloned ancestor paths per selected file.
                if manifest_blobs.is_none() {
                    let bytes = std::mem::size_of::<&Path>();
                    budget.reserve(&path, bytes)?;
                    absent_bytes += bytes;
                    absent.insert(current);
                }
                dir = current.parent();
            }
        }
        Ok(())
    })();
    match (result, reader.finish()) {
        (Err(error), Err(cleanup)) => {
            return Err(format!(
                "{error}; manifest reader cleanup also failed: {cleanup}"
            ));
        }
        (Err(error), _) | (_, Err(error)) => return Err(error),
        (Ok(()), Ok(())) => {}
    }
    // Only successful manifest contexts survive into scanning and baseline
    // loading. The negative cache never crosses snapshot boundaries.
    drop(absent);
    budget.remaining += absent_bytes;
    Ok(manifests)
}

fn dev_only_crates_for_target<'a>(
    target_path: &Path,
    manifests: &'a BTreeMap<PathBuf, BTreeSet<String>>,
) -> Option<&'a BTreeSet<String>> {
    if manifests.is_empty() {
        return None;
    }
    target_path
        .ancestors()
        .skip(1)
        .find_map(|dir| manifests.get(dir))
}

struct ScannedFile {
    findings: Vec<Finding>,
    source: Option<String>,
    ast_error: Option<report::AstParseFailure>,
    baseline_error: Option<report::AstParseFailure>,
    existing_findings: usize,
}

// The scan has already admitted every retained report result. Reuse the
// first nonempty finding vector (all preceding files have no findings)
// and reserve the exact remaining slots before transferring later items.
fn aggregate_findings_storage(scanned: &mut [ScannedFile]) -> Result<Vec<Finding>, String> {
    let total = scanned
        .iter()
        .try_fold(0usize, |count, file| count.checked_add(file.findings.len()))
        .ok_or("report finding count exceeds platform capacity")?;
    let mut findings = scanned
        .iter_mut()
        .find(|file| !file.findings.is_empty())
        .map(|file| std::mem::take(&mut file.findings))
        .unwrap_or_default();
    findings
        .try_reserve_exact(total - findings.len())
        .map_err(|error| format!("cannot reserve aggregate report findings: {error}"))?;
    Ok(findings)
}

// Preserve baseline-first report ordering while transferring each owned
// error into one exactly reserved vector. Only an unadmitted current
// source invalidates an imported compiler report.
fn collect_ast_failures(
    scanned: &mut [ScannedFile],
) -> Result<(Vec<report::AstParseFailure>, bool), String> {
    let total = scanned
        .iter()
        .map(|file| {
            usize::from(file.ast_error.is_some()) + usize::from(file.baseline_error.is_some())
        })
        .try_fold(0usize, usize::checked_add)
        .ok_or("report AST failure count exceeds platform capacity")?;
    let mut failures = Vec::new();
    failures
        .try_reserve_exact(total)
        .map_err(|error| format!("cannot reserve AST report failures: {error}"))?;
    for file in &mut *scanned {
        if let Some(failure) = file.baseline_error.take() {
            failures.push(failure);
        }
    }
    let mut unadmitted_current = false;
    for file in scanned {
        if let Some(failure) = file.ast_error.take() {
            unadmitted_current |= failure.lexical_skipped;
            failures.push(failure);
        }
    }
    Ok((failures, unadmitted_current))
}

impl ScannedFile {
    fn accounted_bytes(&self, path: &Path) -> usize {
        // Each finding accounts its initialized slot and owned text.
        // The vector can also own spare slots after filtering.
        let spare = self.findings.capacity() - self.findings.len();
        let mut bytes = std::mem::size_of::<(usize, Self)>()
            .saturating_add(spare.saturating_mul(std::mem::size_of::<Finding>()));
        for finding in &self.findings {
            bytes = bytes.saturating_add(finding.accounted_bytes());
        }
        // These source snapshots are retained only when the advisory patch
        // needs them. Transfer their allocated buffer charge from the
        // read/wait reservation, and account the later patch-map path too.
        if let Some(source) = &self.source {
            bytes = bytes
                .saturating_add(source.capacity())
                .saturating_add(std::mem::size_of::<PathBuf>())
                .saturating_add(path.as_os_str().len());
        }
        for failure in [&self.ast_error, &self.baseline_error]
            .into_iter()
            .flatten()
        {
            bytes = bytes
                .saturating_add(failure.file.capacity())
                .saturating_add(failure.message.capacity());
        }
        bytes
    }
}

// This is a ceiling on accounted complete report results after selection,
// not a heap/RSS ceiling or a second per-source scanning budget. A failed
// reservation is sticky: no partial aggregate can be emitted.
const MAX_RETAINED_REPORT_BYTES: usize = 128 * 1024 * 1024;

struct ReportRetention {
    remaining: AtomicUsize,
}

impl ReportRetention {
    const EXHAUSTED: usize = usize::MAX;

    fn new(limit: usize) -> Self {
        Self {
            remaining: AtomicUsize::new(limit),
        }
    }

    fn admit(&self, bytes: usize) -> bool {
        self.remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |remaining| {
                (remaining != Self::EXHAUSTED)
                    .then(|| remaining.checked_sub(bytes).unwrap_or(Self::EXHAUSTED))
            })
            .is_ok_and(|remaining| remaining >= bytes)
    }

    fn exhausted(&self) -> bool {
        self.remaining.load(Ordering::Relaxed) == Self::EXHAUSTED
    }
}

struct ScannedSource {
    findings: Vec<Finding>,
    source: Option<String>,
    failure: Option<report::AstParseFailure>,
}

struct HeavyScanRequest<'a> {
    source: String,
    target: &'a discovery::Target,
    dev_only: &'a BTreeSet<String>,
    baseline: bool,
    cargo_diagnostics: Option<&'a CargoDiagnostics>,
    response: mpsc::Sender<Result<ScannedSource, String>>,
}

fn source_failure(
    target: &discovery::Target,
    baseline: bool,
    message: String,
    lexical_skipped: bool,
) -> report::AstParseFailure {
    report::AstParseFailure {
        file: crate::source::report_path(&target.path),
        baseline,
        lexical_skipped,
        message,
    }
}

fn scan_admitted_source(
    source: String,
    target: &discovery::Target,
    dev_only: &BTreeSet<String>,
    baseline: bool,
    cargo_diagnostics: Option<&CargoDiagnostics>,
) -> Result<ScannedSource, String> {
    let (mut findings, error) = scan_crate_source_with_status(&target.path, &source, dev_only);
    if let Some(error @ ScanFailure::FindingEvidenceLimit { .. }) = &error {
        let phase = if baseline { "baseline" } else { "current" };
        return Err(format!("{} ({phase}): {error}", target.path.display()));
    }
    if let Some(diagnostics) = cargo_diagnostics {
        findings.extend(diagnostics.findings(&target.path, &source)?);
    }
    Ok(ScannedSource {
        findings,
        source: Some(source),
        failure: error.map(|error| source_failure(target, baseline, error.to_string(), false)),
    })
}

// Allocating large syntax trees on different OS threads can leave large
// allocator/regex caches on every worker even when those trees never overlap.
// Route the heavy AST work through one persistent lane; its requesting
// worker waits and retains its own Git batch and admission permit.
const HEAVY_SOURCE_BYTES: usize = 256 * 1024;

fn scan_source_version<'a, 'b>(
    reader: &mut discovery::SourceReader<'_>,
    target: &'a discovery::Target,
    dev_only: &'a BTreeSet<String>,
    baseline: bool,
    cargo_diagnostics: Option<&'a CargoDiagnostics>,
    admission: &ScanAdmission,
    buffers: &'b ScanAdmission,
    heavy: Option<&mpsc::Sender<HeavyScanRequest<'a>>>,
) -> Result<(ScannedSource, Option<ScanPermit<'b>>), String> {
    // Reserve the bounded read envelope before opening the file or reading
    // a Git blob. A file may grow after a metadata estimate; don't rely on
    // one for admission. Shrink the reservation to retained buffer capacity.
    let mut buffer = buffers.acquire(SOURCE_READ_RESERVATION)?;
    match reader.read_rust(target)? {
        discovery::Admission::Skipped(reason) => Ok((
            ScannedSource {
                findings: Vec::new(),
                source: None,
                failure: Some(source_failure(target, baseline, reason, true)),
            },
            None,
        )),
        discovery::Admission::Admitted(source) => {
            buffer.shrink_to_source_capacity(&source)?;
            // The buffer reservation remains held throughout waiting and
            // lexical/AST work. The existing active-work budget is separate.
            let _permit = admission.acquire(source.len())?;
            let scanned = if source.len() >= HEAVY_SOURCE_BYTES
                && let Some(heavy) = heavy
            {
                let (response, result) = mpsc::channel();
                heavy
                    .send(HeavyScanRequest {
                        source,
                        target,
                        dev_only,
                        baseline,
                        cargo_diagnostics,
                        response,
                    })
                    .map_err(|_| "scanner heavy source lane closed".to_owned())?;
                result
                    .recv()
                    .map_err(|_| "scanner heavy source result unavailable".to_owned())?
            } else {
                scan_admitted_source(source, target, dev_only, baseline, cargo_diagnostics)
            }?;
            // Return the reservation with the owned source; the caller
            // releases it after dropping the source or admitting the report.
            Ok((scanned, Some(buffer)))
        }
    }
}

fn in_report_scope(options: &Options, finding: &Finding) -> bool {
    let scope = if options.security {
        crate::catalog::security_family(finding.pattern_id).is_some()
    } else {
        options.include_contract_review || crate::catalog::code_quality_rule(finding.pattern_id)
    };
    scope
        && (options.selected_rules.is_empty()
            || options.selected_rules.contains(finding.pattern_id))
}

fn selected_finding(options: &Options, finding: &Finding) -> bool {
    !options.ignored.contains(finding.pattern_id)
        && options
            .severity
            .is_none_or(|limit| finding.severity <= limit)
        && options
            .confidence
            .is_none_or(|confidence| finding.confidence == confidence)
}

// Security reports keep location and stable diagnostic metadata but never
// emit captured source snippets or potentially source-derived cause/fix
// text. Escape untrusted path control characters and spreadsheet formula
// prefixes in the displayed path only. Preserve literal escape markers so
// distinct source paths remain distinguishable. Baseline identity is compared first.
fn security_display_path(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for (index, ch) in path.chars().enumerate() {
        if report::display_control(ch) || ch == '\\' || (index == 0 && ch == '\'') {
            escaped.extend(ch.escape_default());
        } else {
            escaped.push(ch);
        }
    }
    if matches!(
        escaped.trim_start().chars().next(),
        Some('=' | '+' | '-' | '@')
    ) {
        escaped.insert(0, '\'');
    }
    escaped
}

fn security_redact(finding: &mut Finding) {
    let Some(profile) = crate::catalog::security_profile(finding.pattern_id) else {
        return;
    };
    finding.file = security_display_path(&finding.file);
    finding.content = "[source evidence omitted in security review]".to_owned();
    finding.message = format!(
        "Security {} ({}). Observed pattern: {} Review: {} Severity/confidence do not establish exploitability.",
        profile.evidence_level.label(),
        profile.family.label(),
        profile.observation,
        profile.review,
    );
    finding.suggested_fix = None;
}

#[derive(serde::Serialize)]
struct BaselineReport<'a> {
    commit: &'a str,
    existing_findings: usize,
}

#[derive(serde::Serialize)]
struct CargoReport {
    build_succeeded: bool,
}

#[derive(serde::Serialize)]
struct JsonReport<'a> {
    ast_parse_failures: &'a [report::AstParseFailure],
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<BaselineReport<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cargo_diagnostics: Option<CargoReport>,
    findings: &'a [Finding],
    #[serde(skip_serializing_if = "Option::is_none")]
    rule_filter: Option<&'a BTreeSet<String>>,
    scanned_files: usize,
    target: &'a str,
    total_findings: usize,
    scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    security_rules: Option<BTreeMap<&'static str, crate::SecurityProfile>>,
}

// A requested thread count is an upper bound, not a mandate to create
// one OS thread/Git reader per selected file. D09 measurements at 1/4/8/16/32
// workers found no gain at 32 on the measured ordinary source corpus and
// higher allocator/cache retention on skewed heavy sources. Four workers
// are the current conservative ceiling; a caller can request fewer.
const MAX_HYGIENE_WORKERS: usize = 4;

fn scan_worker_count(targets: usize, requested: usize) -> usize {
    if targets == 0 {
        0
    } else if targets <= 20 {
        1
    } else {
        requested.clamp(1, MAX_HYGIENE_WORKERS).min(targets)
    }
}

// Separate bounded payloads: lexical/AST work is weighted by admitted
// source length, while read/wait buffers are reserved before allocation.
// Neither model is a process RSS limit or a budget for retained findings.
const ACTIVE_SOURCE_BUDGET: usize = 512 * 1024;
const MIN_SOURCE_WEIGHT: usize = 16 * 1024;
const SOURCE_READ_RESERVATION: usize = crate::source::MAX_RUST_SOURCE_BYTES as usize + 1;
// Four maximum-size reads, with the extra byte used for rejecting growth.
// Successful reads release only the reservation not backing their buffers.
const BUFFERED_SOURCE_BUDGET: usize = 4 * SOURCE_READ_RESERVATION;

struct ScanAdmission {
    limit: usize,
    used: Mutex<usize>,
    available: Condvar,
}

impl Default for ScanAdmission {
    fn default() -> Self {
        Self::new(ACTIVE_SOURCE_BUDGET)
    }
}

impl ScanAdmission {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            used: Mutex::default(),
            available: Condvar::new(),
        }
    }

    fn weight(&self, bytes: usize) -> usize {
        bytes.max(MIN_SOURCE_WEIGHT).min(self.limit)
    }

    fn acquire(&self, bytes: usize) -> Result<ScanPermit<'_>, String> {
        let weight = self.weight(bytes);
        let poisoned = |_| "scanner source admission lock poisoned".to_owned();
        let used = self.used.lock().map_err(poisoned)?;
        let mut used = self
            .available
            .wait_while(used, |used| *used > self.limit - weight)
            .map_err(poisoned)?;
        *used += weight;
        Ok(ScanPermit {
            admission: self,
            weight,
        })
    }
}

struct ScanPermit<'a> {
    admission: &'a ScanAdmission,
    weight: usize,
}

impl ScanPermit<'_> {
    // A short read may retain a larger allocation after the file shrinks
    // or a buffer grows. Do not release permits for that still-owned space.
    fn shrink_to_source_capacity(&mut self, source: &String) -> Result<(), String> {
        self.shrink_to(source.capacity())
    }

    fn shrink_to(&mut self, bytes: usize) -> Result<(), String> {
        let weight = self.admission.weight(bytes);
        let released = self
            .weight
            .checked_sub(weight)
            .ok_or("scanner source reservation cannot grow after admission")?;
        if released != 0 {
            let mut used = self
                .admission
                .used
                .lock()
                .map_err(|_| "scanner source admission lock poisoned")?;
            *used -= released;
            self.weight = weight;
            drop(used);
            self.admission.available.notify_all();
        }
        Ok(())
    }
}

impl Drop for ScanPermit<'_> {
    fn drop(&mut self) {
        // Normal release also runs on early errors or worker unwinding.
        // On poison, all waiters must wake and return an operational error
        // rather than continue with potentially inconsistent accounting.
        if let Ok(mut used) = self.admission.used.lock() {
            *used -= self.weight;
        }
        self.admission.available.notify_all();
    }
}

struct WorkerScan {
    items: Vec<(usize, ScannedFile)>,
    target_failure: Option<(usize, String)>,
    reader_failure: Option<String>,
}

fn scan(
    root: &Path,
    targets: &[discovery::Target],
    threads: usize,
    options: &Options,
    cargo_diagnostics: Option<&CargoDiagnostics>,
    manifest_blobs: Option<&BTreeMap<PathBuf, discovery::Target>>,
    baseline: Option<&discovery::Baseline>,
) -> Result<Vec<ScannedFile>, String> {
    let mut manifest_budget = ManifestContextBudget::new(MAX_MANIFEST_CONTEXT_BYTES);
    let manifests =
        load_dev_only_crates_by_manifest(root, targets, manifest_blobs, &mut manifest_budget)?;
    let baseline_manifests = if let Some(base) = baseline {
        // The baseline map already owns these target records and paths.
        load_dev_only_crates_by_manifest(
            root,
            base.previous.values(),
            Some(&base.manifests),
            &mut manifest_budget,
        )?
    } else {
        BTreeMap::new()
    };
    let empty_crates = BTreeSet::new();
    let workers = scan_worker_count(targets.len(), threads);
    let next = AtomicUsize::new(0);
    let cutoff = AtomicUsize::new(targets.len());
    let admission = ScanAdmission::default();
    let buffers = ScanAdmission::new(BUFFERED_SOURCE_BUDGET);
    let retention = ReportRetention::new(MAX_RETAINED_REPORT_BYTES);
    std::thread::scope(|scope| {
        let manifests_ref = &manifests;
        let baseline_manifests_ref = &baseline_manifests;
        let empty_ref = &empty_crates;
        let next_ref = &next;
        let cutoff_ref = &cutoff;
        let admission_ref = &admission;
        let buffers_ref = &buffers;
        let retention_ref = &retention;
        let (heavy_sender, heavy_handle) = if workers > 1 {
            let (sender, receiver) = mpsc::channel::<HeavyScanRequest<'_>>();
            let handle = std::thread::Builder::new()
                .spawn_scoped(scope, move || -> Result<(), String> {
                    for request in receiver {
                        let result = scan_admitted_source(
                            request.source,
                            request.target,
                            request.dev_only,
                            request.baseline,
                            request.cargo_diagnostics,
                        );
                        request
                            .response
                            .send(result)
                            .map_err(|_| "scanner heavy source receiver closed".to_owned())?;
                    }
                    Ok(())
                })
                .map_err(|error| format!("cannot start scanner heavy source lane: {error}"))?;
            (Some(sender), Some(handle))
        } else {
            (None, None)
        };
        let mut handles = Vec::new();
        let mut infrastructure_failure = None;
        for _ in 0..workers {
            let heavy = heavy_sender.clone();
            let worker = std::thread::Builder::new().spawn_scoped(scope, move || {
                let mut reader = discovery::SourceReader::new(root);
                let mut items = Vec::new();
                let mut target_failure = None;
                loop {
                    if retention_ref.exhausted() {
                        items.clear();
                    }
                    // Each worker retains its own lazy Git batch, but requests
                    // the next unclaimed source only when it becomes idle.
                    let index = next_ref.fetch_add(1, Ordering::Relaxed);
                    if index >= cutoff_ref.load(Ordering::Relaxed) {
                        break;
                    }
                    let target = &targets[index];
                    let result = (|| -> Result<(ScannedFile, Option<ScanPermit<'_>>), String> {
                        let (previous, baseline_error) = if let Some(previous) =
                            baseline.and_then(|base| base.previous.get(&target.path))
                        {
                            let dev_only =
                                dev_only_crates_for_target(&previous.path, baseline_manifests_ref)
                                    .unwrap_or(empty_ref);
                            let (scanned, source_buffer) = scan_source_version(
                                &mut reader,
                                previous,
                                dev_only,
                                true,
                                None,
                                admission_ref,
                                buffers_ref,
                                heavy.as_ref(),
                            )?;
                            let ScannedSource {
                                findings,
                                source,
                                failure,
                            } = scanned;
                            drop(source);
                            // Do not hold a baseline source buffer while
                            // reserving the current version's input.
                            drop(source_buffer);
                            // Retain only exact multiset identities before scanning
                            // the current version, not baseline report evidence.
                            (BaselineMatches::new(findings, options), failure)
                        } else {
                            (BaselineMatches::default(), None)
                        };
                        let dev_only = dev_only_crates_for_target(&target.path, manifests_ref)
                            .unwrap_or(empty_ref);
                        let (scanned, source_buffer) = scan_source_version(
                            &mut reader,
                            target,
                            dev_only,
                            false,
                            cargo_diagnostics,
                            admission_ref,
                            buffers_ref,
                            heavy.as_ref(),
                        )?;
                        let ScannedSource {
                            mut findings,
                            source,
                            failure: ast_error,
                        } = scanned;
                        // Compare like scopes before counting or canceling baseline matches.
                        findings.retain(|finding| in_report_scope(options, finding));
                        let existing_findings = previous.remove_existing(&mut findings);
                        findings.retain(|finding| selected_finding(options, finding));
                        if options.security {
                            for finding in &mut findings {
                                security_redact(finding);
                            }
                        }
                        if findings.len() < findings.capacity() / 2 || findings.is_empty() {
                            findings.shrink_to_fit();
                        }
                        let source = source.filter(|_| {
                            options.patch.is_some()
                                && findings
                                    .iter()
                                    .any(|finding| finding.suggested_fix.is_some())
                        });
                        Ok((
                            ScannedFile {
                                findings,
                                source,
                                ast_error,
                                baseline_error,
                                existing_findings,
                            },
                            source_buffer,
                        ))
                    })();
                    match result {
                        Ok((item, _source_buffer)) => {
                            // Keep the buffer reservation until the source
                            // is discarded or transferred to report retention.
                            if !retention_ref.exhausted()
                                && retention_ref.admit(item.accounted_bytes(&target.path))
                            {
                                items.push((index, item));
                            } else {
                                // Keep scanning solely to preserve the same
                                // target-error ordering for every worker count.
                                // Once the aggregate cannot be reported, do
                                // not retain any more successful results.
                                items.clear();
                            }
                        }
                        Err(error) => {
                            // All lower indices were already claimed. Let those
                            // workers finish so the first target error is
                            // selected by original order, not timing.
                            cutoff_ref.fetch_min(index, Ordering::Relaxed);
                            target_failure = Some((index, error));
                            break;
                        }
                    }
                }
                if retention_ref.exhausted() {
                    items.clear();
                }
                let mut reader_failure = reader.finish().err();
                if let Some((_, primary)) = &mut target_failure
                    && let Some(cleanup) = reader_failure.take()
                {
                    primary.push_str(&format!("; scanner reader cleanup also failed: {cleanup}"));
                }
                WorkerScan {
                    items,
                    target_failure,
                    reader_failure,
                }
            });
            match worker {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    cutoff.store(0, Ordering::Relaxed);
                    infrastructure_failure = Some(format!("cannot start scanner worker: {error}"));
                    break;
                }
            }
        }
        let mut output = Vec::new();
        let mut first_target_failure: Option<(usize, String)> = None;
        let mut first_reader_failure = None;
        // Join every worker even after failure. A scope's implicit join
        // would otherwise propagate a worker panic rather than report it.
        for handle in handles {
            match handle.join() {
                Ok(WorkerScan {
                    items,
                    target_failure,
                    reader_failure,
                }) => {
                    if let Some((index, error)) = target_failure
                        && first_target_failure
                            .as_ref()
                            .is_none_or(|(first, _)| index < *first)
                    {
                        first_target_failure = Some((index, error));
                    }
                    if let Some(error) = reader_failure {
                        first_reader_failure.get_or_insert(error);
                    }
                    if retention.exhausted() {
                        output.clear();
                    } else {
                        output.extend(items);
                    }
                }
                Err(_) => {
                    infrastructure_failure
                        .get_or_insert_with(|| "scanner worker failed".to_owned());
                }
            }
        }
        // All requesting workers have now dropped their sender clones.
        // Close and join the lane before interpreting any final outcome.
        drop(heavy_sender);
        if let Some(handle) = heavy_handle {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    infrastructure_failure.get_or_insert(error);
                }
                Err(_) => {
                    infrastructure_failure
                        .get_or_insert_with(|| "scanner heavy source lane failed".to_owned());
                }
            }
        }
        if let Some(error) = infrastructure_failure {
            return Err(error);
        }
        if let Some((_, mut error)) = first_target_failure {
            if let Some(cleanup) = first_reader_failure {
                error.push_str(&format!("; scanner reader cleanup also failed: {cleanup}"));
            }
            return Err(error);
        }
        if let Some(error) = first_reader_failure {
            return Err(error);
        }
        if retention.exhausted() {
            return Err(format!(
                "retained report evidence exceeds {MAX_RETAINED_REPORT_BYTES} byte budget"
            ));
        }
        // Completion order is deliberately independent of report order.
        output.sort_unstable_by_key(|(index, _)| *index);
        if output.len() != targets.len()
            || output
                .iter()
                .enumerate()
                .any(|(expected, (actual, _))| expected != *actual)
        {
            return Err("scanner did not complete every selected file".to_owned());
        }
        Ok(output.into_iter().map(|(_, item)| item).collect())
    })
}

type BaselineKind = (&'static str, &'static str, Severity, bool);
type BaselineCauses = [BTreeMap<String, usize>; 2];

#[derive(Default)]
struct BaselineMatches {
    counts: BTreeMap<BaselineKind, BTreeMap<String, BaselineCauses>>,
}

impl BaselineMatches {
    fn kind(finding: &Finding) -> BaselineKind {
        (
            finding.pattern_id,
            finding.rule_name,
            finding.severity,
            finding.confidence == Confidence::High,
        )
    }

    // Keep normalized guard names and ordinary messages in separate
    // namespaces, allowing borrowed string lookups in both.
    fn cause(finding: &Finding) -> (usize, &str) {
        // Only this exact lexical producer embeds a source coordinate in
        // its cause text. Keep the guard name, not the acquisition line.
        // Any unrecognized message retains the full existing identity.
        if finding.pattern_id == crate::catalog::rule::SYNC_LOCK_AWAIT.id()
            && matches!(&finding.evidence, crate::Evidence::Lexical)
            && let Some(body) = finding.message.strip_prefix("Possible synchronous guard '")
            && let Some((name, location)) = body.split_once("' from line ")
            && let Some(line) = location.strip_suffix(" across .await.")
            && !name.is_empty()
            && !name.contains('\'')
            && !line.is_empty()
            && line.bytes().all(|byte| byte.is_ascii_digit())
            && line.parse::<usize>().is_ok_and(|line| line > 0)
        {
            return (1, name);
        }
        (0, finding.message.as_str())
    }

    fn source_identity(finding: &Finding) -> &str {
        // This lexical rule already includes the exact invocation in its
        // message. Other code on the same line is not part of that occurrence.
        if finding.pattern_id == crate::catalog::rule::ZERO_INCLUDE.id()
            && matches!(&finding.evidence, crate::Evidence::Lexical)
        {
            ""
        } else {
            &finding.content
        }
    }

    fn new(findings: Vec<Finding>, options: &Options) -> Self {
        let mut matches = Self::default();
        for finding in findings {
            if !in_report_scope(options, &finding) {
                continue;
            }
            let kind = Self::kind(&finding);
            let empty_source = Self::source_identity(&finding).is_empty();
            let (category, cause) = Self::cause(&finding);
            let message = if category == 0 {
                finding.message
            } else {
                cause.to_owned()
            };
            let content = if empty_source {
                String::new()
            } else {
                finding.content
            };
            // Owned keys use the original Strings whenever they are part
            // of identity; duplicate observations share a single count.
            // File, position, fix and other report-only evidence are freed.
            *matches
                .counts
                .entry(kind)
                .or_default()
                .entry(content)
                .or_default()[category]
                .entry(message)
                .or_default() += 1;
        }
        matches
    }

    fn remove_existing(mut self, findings: &mut Vec<Finding>) -> usize {
        if self.counts.is_empty() || findings.is_empty() {
            return 0;
        }
        let before = findings.len();
        findings.retain(|finding| {
            let (category, message) = Self::cause(finding);
            let Some(count) = self
                .counts
                .get_mut(&Self::kind(finding))
                .and_then(|sources| sources.get_mut(Self::source_identity(finding)))
                .and_then(|messages| messages[category].get_mut(message))
                .filter(|count| **count > 0)
            else {
                return true;
            };
            *count -= 1;
            false
        });
        before - findings.len()
    }
}

fn parse_severity(value: &str) -> Result<Severity, String> {
    match value {
        "P0" => Ok(Severity::Critical),
        "P1" => Ok(Severity::High),
        "P2" => Ok(Severity::Medium),
        _ => Err(format!("invalid severity: {value}")),
    }
}

fn output_identity(path: &Path) -> Result<PathBuf, String> {
    if path.exists() {
        return fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()));
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid output path: {}", path.display()))?;
    let name = path
        .file_name()
        .ok_or_else(|| format!("invalid output path: {}", path.display()))?;
    Ok(fs::canonicalize(parent)
        .map_err(|error| format!("{}: {error}", parent.display()))?
        .join(name))
}

fn git_metadata_path(root: &Path, args: &[&str]) -> Result<PathBuf, String> {
    let bytes = discovery::git(root, args)?;
    let path = discovery::path_from_bytes(bytes.strip_suffix(b"\n").unwrap_or(&bytes))?;
    Ok(root.join(path))
}

fn index_lock_path(index: &Path) -> PathBuf {
    let mut lock = index.as_os_str().to_owned();
    lock.push(".lock");
    lock.into()
}

// Resolve the worktree and shared administrative directories, the actual
// object directory and index. Git can relocate the latter two independently
// via environment variables or filesystem aliases, outside either admin dir.
fn git_output_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    match fs::symlink_metadata(root.join(".git")) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if env::var_os("GIT_DIR").is_none() {
                return Ok(Vec::new());
            }
        }
        Err(error) => return Err(format!("cannot inspect Git metadata: {error}")),
    }
    let mut paths = Vec::new();
    for args in [
        &["rev-parse", "--absolute-git-dir"][..],
        &["rev-parse", "--path-format=absolute", "--git-common-dir"][..],
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ][..],
    ] {
        let path = git_metadata_path(root, args)?;
        paths.push(
            fs::canonicalize(path)
                .map_err(|error| format!("cannot resolve Git metadata: {error}"))?,
        );
    }
    let index = git_metadata_path(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    // Git permits an empty alternate index in a not-yet-created directory.
    // Neither it nor its lock can be an admitted output in that case: output
    // validation also requires an existing, canonicalizable parent directory.
    let parent = index
        .parent()
        .ok_or_else(|| format!("invalid Git index path: {}", index.display()))?;
    match fs::metadata(parent) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(paths),
        Err(error) => return Err(format!("cannot inspect Git index parent: {error}")),
    }
    // The alternate index and its lock need not exist yet. Git can also
    // resolve a symlink before locking, so protect both lock spellings.
    let identity = output_identity(&index)?;
    paths.push(output_identity(&index_lock_path(&index))?);
    paths.push(output_identity(&index_lock_path(&identity))?);
    paths.push(identity);
    Ok(paths)
}

// Only a complete empty listing establishes that none of the output
// candidates are tracked. Use the same framing contract as selection.
fn validate_tracked_output_records(tracked: &[u8]) -> Result<(), String> {
    if let Some(record) = discovery::nul_records(tracked)?.next() {
        let path = discovery::path_from_bytes(record)?;
        return Err(format!(
            "output path conflicts with a Git-tracked file: {}",
            path.display()
        ));
    }
    Ok(())
}

fn validate_outputs(
    root: &Path,
    targets: &[discovery::Target],
    options: &Options,
) -> Result<(), String> {
    if options.csv.is_none() && options.markdown.is_none() && options.patch.is_none() {
        return Ok(());
    }
    let git_paths = git_output_paths(root)?;
    let tracked_root = if git_paths.is_empty() {
        None
    } else {
        Some(fs::canonicalize(root).map_err(|error| format!("{}: {error}", root.display()))?)
    };
    let mut tracked_candidates = BTreeSet::new();
    let mut outputs = BTreeMap::new();
    for path in [&options.csv, &options.markdown, &options.patch]
        .into_iter()
        .flatten()
    {
        let destination = root.join(path);
        match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() && !destination.exists() {
                    return Err(format!(
                        "output path is a dangling symlink: {}",
                        path.display()
                    ));
                }
                let resolved = fs::metadata(&destination)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                if !resolved.is_file() {
                    return Err(format!(
                        "output path is not a regular file: {}",
                        path.display()
                    ));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    // Canonical paths do not distinguish hard-linked aliases.
                    // Refuse multiply linked destinations rather than truncate
                    // another name for a scanned or unrelated file.
                    if resolved.nlink() > 1 {
                        return Err(format!(
                            "output path has multiple hard links: {}",
                            path.display()
                        ));
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
        let identity = output_identity(&destination)?;
        if [&destination, &identity].iter().any(|path| {
            path.components()
                .any(|component| component.as_os_str().eq_ignore_ascii_case(".git"))
        }) || git_paths
            .iter()
            .any(|protected| identity.starts_with(protected))
        {
            return Err(format!(
                "output path conflicts with Git metadata: {}",
                path.display()
            ));
        }
        if [&destination, &identity].iter().any(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Cargo.lock"))
        }) {
            return Err(format!(
                "output path conflicts with a Cargo lockfile: {}",
                path.display()
            ));
        }
        // Manifests are scan inputs (including crate discovery), not report
        // destinations. Reject direct names and aliases before any writes.
        if [&destination, &identity].iter().any(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Cargo.toml"))
        }) {
            return Err(format!(
                "output path conflicts with a Cargo manifest: {}",
                path.display()
            ));
        }
        // A narrow scan must not turn an unselected Rust source into a
        // report, either directly or through a resolved output alias.
        if [&destination, &identity].iter().any(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
        }) {
            return Err(format!(
                "output path conflicts with a Rust source: {}",
                path.display()
            ));
        }
        if let Some(tracked_root) = &tracked_root {
            // Check both the requested entry (including a tracked symlink)
            // and its resolved target against the current checkout's index.
            let parent = destination
                .parent()
                .ok_or_else(|| format!("invalid output path: {}", path.display()))?;
            let name = destination
                .file_name()
                .ok_or_else(|| format!("invalid output path: {}", path.display()))?;
            let entry = fs::canonicalize(parent)
                .map_err(|error| format!("{}: {error}", parent.display()))?
                .join(name);
            for candidate in [&identity, &entry] {
                if let Ok(relative) = candidate.strip_prefix(tracked_root) {
                    tracked_candidates.insert(relative.to_owned());
                }
            }
        }
        if outputs.insert(identity, path.as_path()).is_some() {
            return Err(format!(
                "output path conflicts with another output, scanned source, or Cargo diagnostics input: {}",
                path.display()
            ));
        }
    }
    // Only three destinations can be requested. Compare each input's
    // resolved identity against those destinations and release it before
    // checking the next input, rather than retaining a second source map.
    let check_input = |input: &Path| -> Result<(), String> {
        let identity = output_identity(input)?;
        if let Some(path) = outputs.get(&identity) {
            return Err(format!(
                "output path conflicts with another output, scanned source, or Cargo diagnostics input: {}",
                path.display()
            ));
        }
        Ok(())
    };
    for target in targets {
        let path = root.join(&target.path);
        if path.exists() || path.parent().is_some_and(Path::exists) {
            check_input(&path)?;
        }
    }
    if let Some(path) = &options.cargo_diagnostics {
        check_input(&root.join(path))?;
    }
    if !tracked_candidates.is_empty() {
        // Use one bounded list of literal paths, not an entire index walk
        // or pathspec matching that treats output names as wildcards.
        let mut args = vec![
            "--literal-pathspecs".into(),
            "ls-files".into(),
            "-z".into(),
            "--".into(),
        ];
        args.extend(tracked_candidates.into_iter().map(PathBuf::into_os_string));
        let tracked = discovery::git(root, &args)?;
        validate_tracked_output_records(&tracked)?;
    }
    Ok(())
}

fn execute(options: Options, stdout: &mut impl Write) -> Result<i32, String> {
    let root = root()?;
    let mut baseline = options
        .only_new
        .then(|| discovery::baseline(&root, options.diff.as_deref()))
        .transpose()?;
    // Transfer the already-accounted current selection into execution;
    // the baseline lookup retains only the previous and manifest maps.
    let (targets, mut description) = match &mut baseline {
        Some(base) => (
            std::mem::take(&mut base.current),
            format!("new findings since {}", base.commit),
        ),
        None => targets(&root, &options)?,
    };
    if let Some(target) = targets.iter().find(|target| target.path.to_str().is_none()) {
        return Err(format!(
            "source path cannot be represented as UTF-8: {:?}",
            target.path
        ));
    }
    if options.hotspots {
        return crate::hotspots::run(
            &root,
            &targets,
            &description,
            options.top.unwrap_or(20),
            options.json,
            stdout,
        );
    }
    if options.security {
        description = security_display_path(&description);
        description.push_str(
            " (security review; contract advisories nonblocking; source evidence omitted)",
        );
    } else if options.include_contract_review {
        description.push_str(" (includes contract-review advisories)");
    }
    if !options.selected_rules.is_empty() {
        let ids = options
            .selected_rules
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        description.push_str(&format!(" (only rules: {ids})"));
    }
    validate_outputs(&root, &targets, &options)?;
    let cargo_diagnostics = options
        .cargo_diagnostics
        .as_ref()
        .map(|path| CargoDiagnostics::read(&root, &root.join(path), &targets))
        .transpose()?;
    let build_succeeded = cargo_diagnostics
        .as_ref()
        .map(|capture| capture.build_succeeded);
    let count = targets.len();
    let threads = options
        .threads
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |value| value.get()));
    let staged_manifests = options
        .staged
        .then(|| discovery::staged_manifests(&root, &targets))
        .transpose()?;
    let mut existing_findings = 0;
    let mut sources = BTreeMap::new();
    let mut scanned = scan(
        &root,
        &targets,
        threads,
        &options,
        cargo_diagnostics.as_ref(),
        staged_manifests.as_ref(),
        baseline.as_ref(),
    )?;
    let (mut ast_failures, unadmitted_current) = collect_ast_failures(&mut scanned)?;
    let mut findings = aggregate_findings_storage(&mut scanned)?;
    for (index, scanned) in scanned.into_iter().enumerate() {
        let ScannedFile {
            findings: items,
            source: content,
            existing_findings: existing,
            ..
        } = scanned;
        existing_findings += existing;
        if let Some(content) = content {
            sources.insert(targets[index].path.clone(), content);
        }
        findings.extend(items);
    }
    if baseline.is_some() {
        description.push_str(&format!(
            " ({existing_findings} matching baseline findings omitted)"
        ));
    }
    // A Cargo report cannot be validated for a current source version
    // that was not admitted at all, even in non-gated report mode.
    let incomplete_compiler_source = cargo_diagnostics.is_some() && unadmitted_current;
    if options.security {
        for failure in &mut ast_failures {
            failure.file = security_display_path(&failure.file);
            failure.message = "Security source analysis incomplete; inspect the source or admission limits locally.".to_owned();
        }
    }
    let fail_on = if options.strict {
        Some(Severity::Medium)
    } else {
        options.fail_on
    };
    // Strict mode deliberately gates only high-confidence findings. Heuristic
    // findings remain visible in reports but do not fail the process exit code.
    let exit = if build_succeeded == Some(false)
        || incomplete_compiler_source
        || (fail_on.is_some() && !ast_failures.is_empty())
    {
        2
    } else {
        i32::from(fail_on.is_some_and(|limit| {
            findings.iter().any(|finding| {
                finding.confidence == Confidence::High
                    && finding.severity <= limit
                    && (!options.security || crate::catalog::code_quality_rule(finding.pattern_id))
            })
        }))
    };
    // Validate every patch input before opening any requested report.
    let patch = options
        .patch
        .as_ref()
        .map(|_| report::prepare_patch(&root, &findings, &sources, options.staged))
        .transpose()?;
    if let Some(path) = &options.csv {
        report::write_buffered(&root, path, |output| report::csv(&findings, output))?;
    }
    if let Some(path) = &options.markdown {
        report::write_buffered(&root, path, |output| {
            report::markdown(
                &findings,
                count,
                &description,
                build_succeeded,
                &ast_failures,
                output,
            )
        })?;
    }
    if let (Some(path), Some(patch)) = (&options.patch, patch) {
        report::write_buffered(&root, path, |output| patch.write(output))?;
    }
    if options.json {
        let payload = JsonReport {
            ast_parse_failures: &ast_failures,
            baseline: baseline.as_ref().map(|base| BaselineReport {
                commit: &base.commit,
                existing_findings,
            }),
            cargo_diagnostics: build_succeeded.map(|success| CargoReport {
                build_succeeded: success,
            }),
            findings: &findings,
            rule_filter: (!options.selected_rules.is_empty()).then_some(&options.selected_rules),
            scanned_files: count,
            target: &description,
            total_findings: findings.len(),
            security_rules: options.security.then(|| {
                findings
                    .iter()
                    .filter_map(|finding| {
                        crate::security_profile(finding.pattern_id)
                            .map(|profile| (finding.pattern_id, profile))
                    })
                    .collect()
            }),
            scope: if options.security {
                "security_review"
            } else if options.include_contract_review {
                "including_contract_review"
            } else {
                "code_quality"
            },
        };
        serde_json::to_writer_pretty(&mut *stdout, &payload).map_err(report::output_error)?;
        stdout.write_all(b"\n").map_err(report::output_error)?;
        return Ok(exit);
    }
    if let Some(success) = build_succeeded {
        writeln!(stdout, "{}", report::build_status(success)).map_err(report::output_error)?;
    }
    for line in report::ast_status(&ast_failures) {
        writeln!(stdout, "{}", report::text_value(&line)).map_err(report::output_error)?;
    }
    report::print(
        &findings,
        count,
        &description,
        options.summary_only,
        options.suggest_fixes,
        options.all || options.all_modules,
        stdout,
    )
    .map_err(report::output_error)?;
    if options.annotations {
        report::annotations(&findings, options.suggest_fixes, stdout)
            .map_err(report::output_error)?;
    }
    Ok(exit)
}

fn run_command(args: &[String], stdout: &mut impl Write) -> Result<i32, String> {
    if let [command, rest @ ..] = args
        && command == "pagination-review"
    {
        if matches!(rest, [option] if matches!(option.as_str(), "--help" | "-h")) {
            crate::hygiene::pagination_preview::usage(stdout).map_err(report::output_error)?;
            return Ok(0);
        }
        crate::hygiene::pagination_preview::run(&root()?, rest, stdout)
    } else if let [command, rest @ ..] = args
        && command == "coverage"
    {
        match rest {
            [] => root().and_then(|root| crate::catalog::run(&root, false, stdout)),
            [option] if option == "--json" => {
                root().and_then(|root| crate::catalog::run(&root, true, stdout))
            }
            [option] if option == "--security" => {
                root().and_then(|root| crate::catalog::run_security(&root, false, stdout))
            }
            [first, second]
                if (first == "--security" && second == "--json")
                    || (first == "--json" && second == "--security") =>
            {
                root().and_then(|root| crate::catalog::run_security(&root, true, stdout))
            }
            [option] if matches!(option.as_str(), "--help" | "-h") => {
                usage(stdout).map_err(report::output_error)?;
                Ok(0)
            }
            _ => Err("coverage accepts only --json and --security".to_owned()),
        }
    } else {
        parse(args, stdout)?.map_or(Ok(0), |options| {
            let security = options.security;
            execute(options, stdout).map_err(|error| if security {
                "security review could not be completed; inspect source selection, diagnostic capture, output paths or scanner limits locally".to_owned()
            } else { error })
        })
    }
}

/// Run the doctor CLI and return the diagnostic or operational exit code.
pub fn run(args: &[String]) -> i32 {
    let mut stdout = BufWriter::new(std::io::stdout().lock());
    let result = run_command(args, &mut stdout).and_then(|code| {
        stdout.flush().map_err(report::output_error)?;
        Ok(code)
    });
    match result {
        Ok(code) => code,
        Err(error) => {
            // A failed stderr cannot report its own failure; preserve exit code 2.
            let _stderr_result = writeln!(
                std::io::stderr().lock(),
                "[ERROR] {}",
                report::text_value(&error)
            );
            2
        }
    }
}

#[cfg(test)]
mod scan_worker_tests {
    use super::{
        ACTIVE_SOURCE_BUDGET, BUFFERED_SOURCE_BUDGET, MAX_HYGIENE_WORKERS, MIN_SOURCE_WEIGHT,
        SOURCE_READ_RESERVATION, ScanAdmission, scan_worker_count,
    };

    #[test]
    fn tracked_output_listing_requires_complete_git_records() {
        use super::validate_tracked_output_records;
        assert!(validate_tracked_output_records(b"").is_ok());
        let error = validate_tracked_output_records(b"report.md\0").unwrap_err();
        assert!(error.contains("Git-tracked file: report.md"));
        let error = validate_tracked_output_records(b"report.md\0other.csv\0").unwrap_err();
        assert!(error.contains("Git-tracked file: report.md"));
        for input in [&b"report.md"[..], &b"report.md\0other.csv"[..]] {
            let error = validate_tracked_output_records(input).unwrap_err();
            assert!(error.contains("unterminated Git NUL-delimited record"));
        }
        for input in [&b"\0"[..], &b"report.md\0\0"[..]] {
            let error = validate_tracked_output_records(input).unwrap_err();
            assert!(error.contains("empty Git NUL-delimited record"));
        }
    }

    #[test]
    fn manifest_context_accounts_retained_dependency_capacity() {
        use super::{ManifestContextBudget, manifest_context_bytes};
        use std::collections::BTreeSet;
        use std::path::{Path, PathBuf};

        let directory = Path::new("crate");
        let mut dependency = String::with_capacity(256);
        dependency.push_str("helper");
        let capacity = dependency.capacity();
        let dependencies = BTreeSet::from([dependency]);
        let entry = std::mem::size_of::<(PathBuf, BTreeSet<String>)>();
        let expected = entry + directory.as_os_str().len();
        let expected = expected + std::mem::size_of::<String>() + capacity;
        let bytes = manifest_context_bytes(directory, &dependencies);
        assert_eq!(bytes, expected);
        let mut insufficient = ManifestContextBudget::new(expected - 1);
        assert!(insufficient.reserve(directory, bytes).is_err());
        let mut exact = ManifestContextBudget::new(expected);
        exact.reserve(directory, bytes).unwrap();
        assert_eq!(exact.remaining, 0);

        let manifest = r#"
[dependencies]
common_name = "1"

[dev-dependencies]
common-name = "1"
plain_helper = "1"
hyphen-helper = "1"

[target.'cfg(unix)'.dev-dependencies]
plain_helper = "1"
target-helper = "1"
"#;
        let parsed = crate::parse_dev_only_crates(manifest).unwrap();
        assert_eq!(
            parsed,
            BTreeSet::from([
                "hyphen_helper".to_owned(),
                "plain_helper".to_owned(),
                "target_helper".to_owned(),
            ])
        );
    }

    #[test]
    fn manifest_context_budget_shares_snapshots_and_releases_negative_cache() {
        use super::{
            ManifestContextBudget, dev_only_crates_for_target, discovery,
            load_dev_only_crates_by_manifest, manifest_context_bytes,
        };
        use std::collections::{BTreeMap, BTreeSet};
        use std::path::{Path, PathBuf};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[dev-dependencies]\nfoo-bar = \"1\"",
        )
        .unwrap();
        let targets = ["src/a.rs", "src/b.rs"].map(|path| discovery::Target {
            path: PathBuf::from(path),
            blob: None,
        });
        let manifest = PathBuf::from("Cargo.toml");
        let expected = BTreeSet::from(["foo_bar".to_owned()]);
        let directory = PathBuf::new();
        let positive = manifest_context_bytes(&directory, &expected);
        let negative = std::mem::size_of::<&Path>();
        let mut budget = ManifestContextBudget::new(positive * 2 + negative);
        let current = load_dev_only_crates_by_manifest(root, &targets, None, &mut budget).unwrap();
        assert_eq!(current[&directory], expected);
        assert_eq!(
            dev_only_crates_for_target(Path::new("src/a.rs"), &current),
            Some(&expected)
        );
        assert_eq!(budget.remaining, positive + negative);
        let mut exact_working = ManifestContextBudget::new(positive + negative);
        let working =
            load_dev_only_crates_by_manifest(root, &targets, None, &mut exact_working).unwrap();
        assert_eq!(working, current);
        assert_eq!(exact_working.remaining, negative);
        let baseline_blobs = BTreeMap::from([(
            manifest.clone(),
            discovery::Target {
                path: manifest.clone(),
                blob: None,
            },
        )]);
        let previous_targets: BTreeMap<_, _> = targets
            .iter()
            .map(|target| (target.path.clone(), target.clone()))
            .collect();
        let previous = load_dev_only_crates_by_manifest(
            root,
            previous_targets.values(),
            Some(&baseline_blobs),
            &mut budget,
        )
        .unwrap();
        assert_eq!(previous, current);
        assert_eq!(budget.remaining, negative);
        let mut exact = ManifestContextBudget::new(positive);
        let snapshot = load_dev_only_crates_by_manifest(
            root,
            previous_targets.values(),
            Some(&baseline_blobs),
            &mut exact,
        )
        .unwrap();
        assert_eq!(snapshot, current);
        assert_eq!(exact.remaining, 0);
        let nested = BTreeMap::from([
            (directory, expected.clone()),
            (PathBuf::from("src"), BTreeSet::new()),
        ]);
        assert!(
            dev_only_crates_for_target(Path::new("src/deep/a.rs"), &nested)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            dev_only_crates_for_target(Path::new("src-other/a.rs"), &nested),
            Some(&expected)
        );
        std::fs::create_dir_all(root.join("child/deep")).unwrap();
        std::fs::write(
            root.join("child/Cargo.toml"),
            "[dev-dependencies]\nchild-helper = \"1\"",
        )
        .unwrap();
        let mixed_targets =
            ["child/deep/a.rs", "src/a.rs", "child/deep/b.rs"].map(|path| discovery::Target {
                path: PathBuf::from(path),
                blob: None,
            });
        let mut mixed_budget = ManifestContextBudget::new(4096);
        let mixed = load_dev_only_crates_by_manifest(root, &mixed_targets, None, &mut mixed_budget)
            .unwrap();
        assert_eq!(
            dev_only_crates_for_target(Path::new("child/deep/a.rs"), &mixed),
            Some(&BTreeSet::from(["child_helper".to_owned()]))
        );
        assert_eq!(
            dev_only_crates_for_target(Path::new("src/a.rs"), &mixed),
            Some(&expected)
        );
        assert!(
            load_dev_only_crates_by_manifest(root, &targets, Some(&BTreeMap::new()), &mut exact)
                .unwrap()
                .is_empty()
        );
        assert!(
            load_dev_only_crates_by_manifest(root, &targets, None, &mut budget)
                .unwrap_err()
                .contains("manifest context exceeds")
        );
        let mut too_small = ManifestContextBudget::new(negative - 1);
        assert!(
            load_dev_only_crates_by_manifest(root, &targets, None, &mut too_small)
                .unwrap_err()
                .contains(&Path::new("src").join("Cargo.toml").display().to_string())
        );
    }

    #[test]
    fn baseline_multiset_retains_only_distinct_invocation_identities() {
        use super::{BaselineMatches, Options};
        use crate::hygiene::scan_crate_source_with_status;
        use std::{collections::BTreeSet, path::Path};

        let invocation = "include!(\"local.rs\");";
        let source = format!("{}\n", invocation.repeat(64));
        let (findings, error) =
            scan_crate_source_with_status(Path::new("old.rs"), &source, &BTreeSet::new());
        assert!(error.is_none(), "{error:?}");
        assert_eq!(findings.len(), 64);
        let mut current = findings.clone();
        for finding in &mut current {
            finding.file = "new.rs".to_owned();
            finding.line += 5;
            finding.content = "different surrounding source".to_owned();
        }
        current.push(current[0].clone());
        let expected = current[64].clone();

        let matches = BaselineMatches::new(findings, &Options::default());
        assert_eq!(matches.counts.len(), 1);
        let sources = matches.counts.values().next().unwrap();
        assert_eq!(sources.len(), 1);
        let causes = &sources[""][0];
        assert_eq!(causes.len(), 1);
        assert_eq!(causes.values().copied().next(), Some(64));
        assert_eq!(matches.remove_existing(&mut current), 64);
        assert_eq!(current, vec![expected]);
    }

    #[test]
    fn ast_failures_preserve_baseline_first_order_and_current_admission_flag() {
        use super::{ScannedFile, collect_ast_failures, report};
        let failure = |file: &str, baseline, lexical_skipped| report::AstParseFailure {
            file: file.to_owned(),
            baseline,
            lexical_skipped,
            message: "failed".to_owned(),
        };
        let file = |baseline_error, ast_error| ScannedFile {
            findings: Vec::new(),
            source: None,
            ast_error,
            baseline_error,
            existing_findings: 0,
        };
        let mut scanned = [
            file(
                Some(failure("a.rs", true, true)),
                Some(failure("a.rs", false, false)),
            ),
            file(None, Some(failure("b.rs", false, false))),
            file(Some(failure("c.rs", true, false)), None),
        ];
        let (errors, unadmitted_current) = collect_ast_failures(&mut scanned).unwrap();
        assert!(!unadmitted_current);
        assert_eq!(errors.len(), 4);
        let order: Vec<_> = errors
            .iter()
            .map(|error| (error.file.as_str(), error.baseline))
            .collect();
        assert_eq!(order[0], ("a.rs", true));
        assert_eq!(order[1], ("c.rs", true));
        assert_eq!(order[2], ("a.rs", false));
        assert_eq!(order[3], ("b.rs", false));
        assert_eq!(
            errors.capacity(),
            Vec::<report::AstParseFailure>::with_capacity(4).capacity()
        );
        let all_transferred = scanned
            .iter()
            .all(|file| file.baseline_error.is_none() && file.ast_error.is_none());
        assert!(all_transferred);

        let mut current = [file(None, Some(failure("d.rs", false, true)))];
        let (_, unadmitted_current) = collect_ast_failures(&mut current).unwrap();
        assert!(unadmitted_current);
        let (empty, unadmitted_current) = collect_ast_failures(&mut current).unwrap();
        assert!(empty.is_empty());
        assert!(!unadmitted_current);
    }

    #[test]
    fn aggregate_findings_reuses_first_nonempty_storage_and_preserves_order() {
        use super::{ScannedFile, aggregate_findings_storage};
        use crate::{Confidence, Evidence, Finding, Severity};
        let finding = |line| Finding {
            pattern_id: "P-TEST",
            rule_name: "Test",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            file: "file.rs".to_owned(),
            line,
            content: String::new(),
            message: String::new(),
            suggested_fix: None,
            evidence: Evidence::Ast,
        };
        let file = |findings| ScannedFile {
            findings,
            source: None,
            ast_error: None,
            baseline_error: None,
            existing_findings: 0,
        };
        let mut first = Vec::with_capacity(4);
        first.push(finding(1));
        first.push(finding(2));
        let pointer = first.as_ptr();
        let mut scanned = [
            file(Vec::new()),
            file(first),
            file(Vec::new()),
            file(vec![finding(3), finding(4)]),
        ];
        let mut aggregate = aggregate_findings_storage(&mut scanned).unwrap();
        assert_eq!(aggregate.as_ptr(), pointer);
        assert_eq!(aggregate.len(), 2);
        assert!(scanned[1].findings.is_empty());
        for file in scanned {
            aggregate.extend(file.findings);
        }
        assert_eq!(aggregate.as_ptr(), pointer);
        let lines: Vec<_> = aggregate.iter().map(|finding| finding.line).collect();
        assert_eq!(lines, [1, 2, 3, 4]);

        let mut scanned = [file(vec![finding(1)]), file(vec![finding(2), finding(3)])];
        let mut aggregate = aggregate_findings_storage(&mut scanned).unwrap();
        let capacity = aggregate.capacity();
        assert_eq!(capacity, Vec::<Finding>::with_capacity(3).capacity());
        for file in scanned {
            aggregate.extend(file.findings);
        }
        assert_eq!(aggregate.len(), 3);
        assert_eq!(aggregate.capacity(), capacity);
        let empty = aggregate_findings_storage(&mut [file(Vec::new())]).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.capacity(), 0);
    }

    #[test]
    fn retained_report_budget_accepts_exact_concurrent_total_and_stays_exhausted() {
        use super::ReportRetention;
        let budget = ReportRetention::new(16);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4).map(|_| scope.spawn(|| budget.admit(4))).collect();
            for handle in handles {
                assert!(handle.join().unwrap());
            }
        });
        assert!(!budget.exhausted());
        assert!(budget.admit(0));
        assert!(!budget.admit(1));
        assert!(budget.exhausted());
        assert!(!budget.admit(0));
        let oversized = ReportRetention::new(16);
        assert!(!oversized.admit(usize::MAX));
        assert!(oversized.exhausted());
    }

    #[test]
    fn retained_report_accounts_spare_finding_slots_and_owned_text_capacity() {
        use super::{ReportRetention, ScannedFile, report};
        use crate::{Confidence, Evidence, Finding, Severity};
        let owned = |value: &str| {
            let mut text = String::with_capacity(128);
            text.push_str(value);
            text
        };
        let code = owned("clippy::test");
        let code_capacity = code.capacity();
        let finding = Finding {
            pattern_id: "P-TEST",
            rule_name: "Test",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            file: owned("file.rs"),
            line: 1,
            content: owned("line"),
            message: owned("message"),
            suggested_fix: Some(owned("fix")),
            evidence: Evidence::Clippy { code, column: 1 },
        };
        let text_capacity = finding.file.capacity()
            + finding.content.capacity()
            + finding.message.capacity()
            + finding.suggested_fix.as_ref().unwrap().capacity()
            + code_capacity;
        assert_eq!(
            finding.accounted_bytes(),
            std::mem::size_of::<Finding>() + text_capacity
        );
        let mut findings = Vec::with_capacity(2);
        findings.push(finding);
        let failure = report::AstParseFailure {
            file: owned("file.rs"),
            baseline: false,
            lexical_skipped: false,
            message: owned("parse failed"),
        };
        let failure_capacity = failure.file.capacity() + failure.message.capacity();
        let expected = std::mem::size_of::<(usize, ScannedFile)>()
            + findings.capacity() * std::mem::size_of::<Finding>()
            + text_capacity
            + failure_capacity;
        let item = ScannedFile {
            findings,
            source: None,
            ast_error: Some(failure),
            baseline_error: None,
            existing_findings: 0,
        };
        let actual = item.accounted_bytes(std::path::Path::new("file.rs"));
        assert_eq!(actual, expected);
        assert!(ReportRetention::new(expected).admit(actual));
        assert!(!ReportRetention::new(expected - 1).admit(actual));
    }

    #[test]
    fn retained_report_accounts_compiler_evidence_patch_source_and_failures() {
        use super::{ReportRetention, ScannedFile, report};
        use crate::{Confidence, Evidence, Finding, Severity};
        let native = Finding {
            pattern_id: "P-TEST",
            rule_name: "Test",
            severity: Severity::Medium,
            confidence: Confidence::Heuristic,
            file: "file.rs".to_owned(),
            line: 1,
            content: "line".to_owned(),
            message: "message".to_owned(),
            suggested_fix: Some("fix".to_owned()),
            evidence: Evidence::Ast,
        };
        let imported = Finding {
            evidence: Evidence::Clippy {
                code: "clippy::test".to_owned(),
                column: 1,
            },
            ..native.clone()
        };
        assert_eq!(
            imported.accounted_bytes(),
            native.accounted_bytes() + "clippy::test".len()
        );
        let path = std::path::Path::new("file.rs");
        let item = ScannedFile {
            findings: vec![native, imported],
            source: None,
            ast_error: None,
            baseline_error: None,
            existing_findings: 0,
        };
        let original = item.accounted_bytes(path);
        let mut with_evidence = item;
        let mut source = String::with_capacity(256 * 1024);
        source.push_str("source");
        let source_capacity = source.capacity();
        with_evidence.source = Some(source);
        with_evidence.ast_error = Some(report::AstParseFailure {
            file: "file.rs".to_owned(),
            baseline: false,
            lexical_skipped: false,
            message: "parse failed".to_owned(),
        });
        with_evidence.baseline_error = Some(report::AstParseFailure {
            file: "file.rs".to_owned(),
            baseline: true,
            lexical_skipped: false,
            message: "baseline failed".to_owned(),
        });
        let accounted = with_evidence.accounted_bytes(path);
        let expected = original
            + source_capacity
            + std::mem::size_of::<std::path::PathBuf>()
            + path.as_os_str().len()
            + 2 * "file.rs".len()
            + "parse failed".len()
            + "baseline failed".len();
        assert_eq!(accounted, expected);

        // A tiny patch source can own a much larger buffer after a short
        // read. The aggregate admission must not release that charge early.
        let exact = ReportRetention::new(expected);
        assert!(exact.admit(accounted));
        assert!(!exact.exhausted());
        let insufficient = ReportRetention::new(expected - 1);
        assert!(!insufficient.admit(accounted));
        assert!(insufficient.exhausted());
    }

    #[test]
    fn source_weights_allow_small_work_and_admit_large_source_exclusively() {
        let admission = ScanAdmission::default();
        assert_eq!(admission.weight(0), MIN_SOURCE_WEIGHT);
        assert_eq!(admission.weight(430_918), 430_918);
        assert_eq!(admission.weight(usize::MAX), ACTIVE_SOURCE_BUDGET);
        let heavy = admission.acquire(430_918).unwrap();
        let small = admission.acquire(20_000).unwrap();
        assert_eq!(*admission.used.lock().unwrap(), 450_918);
        drop(small);
        drop(heavy);
        let exclusive = admission.acquire(usize::MAX).unwrap();
        assert_eq!(*admission.used.lock().unwrap(), ACTIVE_SOURCE_BUDGET);
        drop(exclusive);
        assert_eq!(*admission.used.lock().unwrap(), 0);
    }

    #[test]
    fn source_admission_waits_and_releases_after_unwind() {
        use std::sync::mpsc;
        use std::time::Duration;
        let admission = ScanAdmission::default();
        let heavy = admission.acquire(430_918).unwrap();
        std::thread::scope(|scope| {
            let (started_tx, started_rx) = mpsc::channel();
            let (admitted_tx, admitted_rx) = mpsc::channel();
            let admission = &admission;
            let worker = scope.spawn(move || {
                started_tx.send(()).unwrap();
                let result = std::panic::catch_unwind(|| {
                    let _permit = admission.acquire(430_918).unwrap();
                    admitted_tx.send(()).unwrap();
                    panic!("exercise permit cleanup");
                });
                assert!(result.is_err());
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(
                admitted_rx.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            drop(heavy);
            admitted_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            worker.join().unwrap();
        });
        assert_eq!(*admission.used.lock().unwrap(), 0);
    }

    #[test]
    fn buffered_source_admission_charges_retained_capacity_not_short_read_length() {
        let buffers = ScanAdmission::new(BUFFERED_SOURCE_BUDGET);
        let active = ScanAdmission::default();
        let mut source = String::with_capacity(256 * 1024);
        source.push_str("fn example() {}");
        let mut buffer = buffers.acquire(SOURCE_READ_RESERVATION).unwrap();
        buffer.shrink_to_source_capacity(&source).unwrap();
        assert_eq!(*buffers.used.lock().unwrap(), source.capacity());

        // Parsing work remains based on source length, not spare capacity.
        let work = active.acquire(source.len()).unwrap();
        assert_eq!(*active.used.lock().unwrap(), MIN_SOURCE_WEIGHT);
        drop(work);
        assert_eq!(*active.used.lock().unwrap(), 0);

        // Once the allocation is actually released, so is its reservation.
        drop(source);
        drop(buffer);
        assert_eq!(*buffers.used.lock().unwrap(), 0);
    }

    #[test]
    fn buffered_source_admission_reserves_before_read_and_releases_unused_payload() {
        use std::sync::mpsc;
        use std::time::Duration;

        let buffers = ScanAdmission::new(BUFFERED_SOURCE_BUDGET);
        let mut first = buffers.acquire(SOURCE_READ_RESERVATION).unwrap();
        let mut second = buffers.acquire(SOURCE_READ_RESERVATION).unwrap();
        let third = buffers.acquire(SOURCE_READ_RESERVATION).unwrap();
        let fourth = buffers.acquire(SOURCE_READ_RESERVATION).unwrap();
        assert_eq!(*buffers.used.lock().unwrap(), BUFFERED_SOURCE_BUDGET);

        std::thread::scope(|scope| {
            let (started_tx, started_rx) = mpsc::channel();
            let (admitted_tx, admitted_rx) = mpsc::channel();
            let buffers = &buffers;
            let worker = scope.spawn(move || {
                started_tx.send(()).unwrap();
                let _buffer = buffers.acquire(SOURCE_READ_RESERVATION).unwrap();
                admitted_tx.send(()).unwrap();
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(
                admitted_rx.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            first.shrink_to(0).unwrap();
            // One shrunken buffer still retains its floor weight.
            assert_eq!(
                admitted_rx.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            second.shrink_to(0).unwrap();
            admitted_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            worker.join().unwrap();
        });
        assert_eq!(
            *buffers.used.lock().unwrap(),
            2 * SOURCE_READ_RESERVATION + 2 * MIN_SOURCE_WEIGHT
        );
        assert!(first.shrink_to(SOURCE_READ_RESERVATION).is_err());
        drop((first, second, third, fourth));
        assert_eq!(*buffers.used.lock().unwrap(), 0);
    }

    #[test]
    fn worker_count_keeps_small_scans_serial_and_bounds_large_requests() {
        assert_eq!(scan_worker_count(0, usize::MAX), 0);
        assert_eq!(scan_worker_count(20, 32), 1);
        assert_eq!(scan_worker_count(21, 4), 4);
        assert_eq!(scan_worker_count(21, usize::MAX), MAX_HYGIENE_WORKERS);
        assert_eq!(scan_worker_count(2000, usize::MAX), MAX_HYGIENE_WORKERS);
        assert_eq!(scan_worker_count(2000, 0), 1);
    }
}

#[cfg(test)]
mod security_display_tests {
    #[test]
    fn security_display_path_escapes_controls_and_formula_prefixes() {
        let raw = " =tenant\r\u{202e}.rs";
        let shown = super::security_display_path(raw);
        assert!(shown.starts_with("' =tenant"));
        assert!(shown.contains("\\r"));
        assert!(shown.contains("\\u{202e}"));
        assert!(!shown.contains('\r'));
        assert!(!shown.contains('\u{202e}'));
        assert_eq!(
            super::security_display_path("src/tenant.rs"),
            "src/tenant.rs"
        );
        assert_eq!(super::security_display_path("src/a\n.rs"), r"src/a\n.rs");
        assert_eq!(super::security_display_path(r"src/a\n.rs"), r"src/a\\n.rs");
        assert_eq!(super::security_display_path("=file.rs"), "'=file.rs");
        assert_eq!(super::security_display_path("'=file.rs"), r"\'=file.rs");
        assert_eq!(super::security_display_path("src/it's.rs"), "src/it's.rs");
    }
}
