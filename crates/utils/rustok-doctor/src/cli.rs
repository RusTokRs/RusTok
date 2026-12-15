use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{
    Confidence, Finding, Severity, compiler::CargoDiagnostics, discovery, parse_dev_only_crates,
    report, scan_crate_source,
};

#[derive(Default)]
struct Options {
    hotspots: bool,
    top: Option<usize>,
    crate_names: Option<String>,
    path: Option<PathBuf>,
    all: bool,
    all_modules: bool,
    staged: bool,
    changed: bool,
    diff: Option<String>,
    only_new: bool,
    summary_only: bool,
    strict: bool,
    severity: Option<String>,
    json: bool,
    suggest_fixes: bool,
    markdown: Option<PathBuf>,
    csv: Option<PathBuf>,
    patch: Option<PathBuf>,
    annotations: bool,
    fail_on: Option<String>,
    ignored: BTreeSet<String>,
    threads: Option<usize>,
    cargo_diagnostics: Option<PathBuf>,
}

#[expect(clippy::print_stdout, reason = "The command help is written to stdout")]
fn usage() {
    println!("Usage: cargo xtask doctor coverage [--json]");
    println!(
        "Usage: cargo xtask doctor hotspots [--crate NAME | --path PATH | --all-modules | --all | --staged | --changed | --diff REF] [--top N] [--json]"
    );
    println!(
        "Usage: cargo xtask doctor hygiene [--crate NAME | --path PATH | --all-modules | --all | --staged | --changed | --diff REF]"
    );
    println!("  [--severity P0|P1|P2] [--strict | --fail-on P0|P1|P2] [--ignore-rule IDS]");
    println!("  [--json] [--summary-only] [--suggest-fixes] [--csv FILE]");
    println!("  [--markdown-report FILE] [--patch FILE] [--github-annotations] [--threads N]");
    println!("  [--cargo-diagnostics FILE] [--only-new with --diff REF or --changed]");
}

fn parse(args: &[String]) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        let mut value = || {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{argument} requires a value"))
        };
        match argument.as_str() {
            "hygiene" => {}
            "hotspots" if !options.hotspots => options.hotspots = true,
            "--help" | "-h" => {
                usage();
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
            "--summary-only" => options.summary_only = true,
            "--strict" => options.strict = true,
            "--severity" => options.severity = Some(value()?),
            "--json" => options.json = true,
            "--suggest-fixes" => options.suggest_fixes = true,
            "--markdown-report" => options.markdown = Some(value()?.into()),
            "--csv" => options.csv = Some(value()?.into()),
            "--patch" => options.patch = Some(value()?.into()),
            "--github-annotations" => options.annotations = true,
            "--fail-on" => options.fail_on = Some(value()?),
            "--cargo-diagnostics" => {
                if options.cargo_diagnostics.is_some() {
                    return Err("--cargo-diagnostics accepts one Cargo JSON stream".to_owned());
                }
                options.cargo_diagnostics = Some(value()?.into());
            }
            "--ignore-rule" => {
                options.ignored = value()?
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_owned)
                    .collect()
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
    for threshold in [options.severity.as_deref(), options.fail_on.as_deref()]
        .into_iter()
        .flatten()
    {
        if !matches!(threshold, "P0" | "P1" | "P2") {
            return Err(format!("invalid severity: {threshold}"));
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
    if options.threads == Some(0) {
        return Err("threads must be a positive integer".to_owned());
    }
    if options.top == Some(0) || (options.top.is_some() && !options.hotspots) {
        return Err("--top requires hotspots and a positive integer".to_owned());
    }
    if options.hotspots
        && (options.strict
            || options.severity.is_some()
            || options.fail_on.is_some()
            || options.summary_only
            || options.suggest_fixes
            || options.csv.is_some()
            || options.markdown.is_some()
            || options.patch.is_some()
            || options.annotations
            || options.cargo_diagnostics.is_some()
            || !options.ignored.is_empty()
            || options.threads.is_some())
    {
        return Err("hotspots accepts selection, --top and --json options".to_owned());
    }
    if options.only_new && (options.hotspots || !(options.changed || options.diff.is_some())) {
        return Err("--only-new requires hygiene with --diff REF or --changed".to_owned());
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
    Ok(Some(options))
}

fn root() -> Result<PathBuf, String> {
    let cwd = env::current_dir().map_err(|error| error.to_string())?;
    let bytes = match discovery::git(&cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(cwd),
    };
    let path = String::from_utf8(bytes).map_err(|error| error.to_string())?;
    Ok(PathBuf::from(path.trim()))
}

fn targets(root: &Path, options: &Options) -> Result<(Vec<discovery::Target>, String), String> {
    if options.staged {
        return Ok((discovery::staged(root)?, "git staged files".to_owned()));
    }
    if options.changed {
        return Ok((
            discovery::changed(root, None)?,
            "working tree modified files".to_owned(),
        ));
    }
    if let Some(reference) = &options.diff {
        return Ok((
            discovery::changed(root, Some(reference))?,
            format!("git diff against {reference}"),
        ));
    }
    let mut files = BTreeSet::new();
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
    Ok((
        files
            .into_iter()
            .map(|path| discovery::Target { path, blob: None })
            .collect(),
        description,
    ))
}

fn load_dev_only_crates_by_manifest(
    root: &Path,
    targets: &[discovery::Target],
    baseline: Option<&BTreeMap<PathBuf, discovery::Target>>,
) -> Result<BTreeMap<PathBuf, BTreeSet<String>>, String> {
    let mut manifests = BTreeMap::new();
    let mut absent = BTreeSet::new();
    for target in targets {
        let mut dir = target.path.parent();
        while let Some(current) = dir {
            let path = current.join("Cargo.toml");
            if manifests.contains_key(&path) {
                break;
            }
            if !absent.contains(&path) {
                let content = match baseline {
                    Some(tree) => tree
                        .get(&path)
                        .map(|manifest| discovery::read(root, manifest))
                        .transpose()?,
                    None => discovery::read_manifest(root, &path)?,
                };
                if let Some(content) = content {
                    manifests.insert(path, parse_dev_only_crates(&content));
                    break;
                }
                absent.insert(path);
            }
            dir = current.parent();
        }
    }
    Ok(manifests)
}

fn dev_only_crates_for_target<'a>(
    target_path: &Path,
    manifests: &'a BTreeMap<PathBuf, BTreeSet<String>>,
) -> Option<&'a BTreeSet<String>> {
    let mut dir = target_path.parent();
    while let Some(current) = dir {
        let candidate = current.join("Cargo.toml");
        if let Some(crates) = manifests.get(&candidate) {
            return Some(crates);
        }
        dir = current.parent();
    }
    None
}

fn scan(
    root: &Path,
    targets: &[discovery::Target],
    threads: usize,
    capture_sources: bool,
    cargo_diagnostics: Option<&CargoDiagnostics>,
    baseline_manifests: Option<&BTreeMap<PathBuf, discovery::Target>>,
) -> Result<Vec<(Vec<Finding>, Option<String>)>, String> {
    let manifests = load_dev_only_crates_by_manifest(root, targets, baseline_manifests)?;
    let empty_crates = BTreeSet::new();
    let workers = if targets.len() > 20 {
        threads.min(targets.len()).max(1)
    } else {
        1
    };
    let chunk_size = targets.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        let manifests_ref = &manifests;
        let empty_ref = &empty_crates;
        let handles: Vec<_> = targets
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|target| {
                            let source = discovery::read(root, target)?;
                            let dev_only = dev_only_crates_for_target(&target.path, manifests_ref)
                                .unwrap_or(empty_ref);
                            let mut findings = scan_crate_source(&target.path, &source, dev_only);
                            if let Some(diagnostics) = cargo_diagnostics {
                                findings.extend(diagnostics.findings(&target.path, &source)?);
                            }
                            let source =
                                (capture_sources && !findings.is_empty()).then_some(source);
                            Ok((findings, source))
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
            })
            .collect();
        let mut output = Vec::new();
        for handle in handles {
            output.extend(
                handle
                    .join()
                    .map_err(|_| "scanner worker failed".to_owned())??,
            );
        }
        Ok(output)
    })
}

fn remove_existing(findings: &mut Vec<Finding>, previous: &[Finding]) -> usize {
    fn kind(finding: &Finding) -> (&'static str, &'static str, Severity, bool) {
        (
            finding.pattern_id,
            finding.rule_name,
            finding.severity,
            finding.confidence == Confidence::High,
        )
    }

    let mut counts = BTreeMap::<_, BTreeMap<&str, usize>>::new();
    for finding in previous {
        *counts
            .entry(kind(finding))
            .or_default()
            .entry(&finding.content)
            .or_default() += 1;
    }
    let before = findings.len();
    findings.retain(|finding| {
        let Some(count) = counts
            .get_mut(&kind(finding))
            .and_then(|sources| sources.get_mut(finding.content.as_str()))
            .filter(|count| **count > 0)
        else {
            return true;
        };
        *count -= 1;
        false
    });
    before - findings.len()
}

fn threshold(severity: Severity, limit: &str) -> bool {
    let maximum = match limit {
        "P0" => Severity::Critical,
        "P1" => Severity::High,
        _ => Severity::Medium,
    };
    severity <= maximum
}

fn output_identity(path: &Path) -> Result<PathBuf, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            return fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", path.display())),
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

fn validate_outputs(
    root: &Path,
    targets: &[discovery::Target],
    options: &mut Options,
) -> Result<(), String> {
    let mut destinations = BTreeSet::new();
    let mut existing = Vec::new();
    for path in [&mut options.csv, &mut options.markdown, &mut options.patch]
        .into_iter()
        .flatten()
    {
        let resolved = output_identity(&root.join(&*path))?;
        if !destinations.insert(resolved.clone()) {
            return Err(format!("output paths conflict: {}", path.display()));
        }
        if resolved
            .try_exists()
            .map_err(|error| format!("{}: {error}", path.display()))?
        {
            if !resolved.is_file() {
                return Err(format!(
                    "expected a regular output file: {}",
                    path.display()
                ));
            }
            let handle = fs::OpenOptions::new()
                .write(true)
                .open(&resolved)
                .and_then(same_file::Handle::from_file)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if existing.contains(&handle) {
                return Err(format!("output paths conflict: {}", path.display()));
            }
            existing.push(handle);
        }
        *path = resolved;
    }
    if destinations.is_empty() {
        return Ok(());
    }
    let manifest_paths: BTreeSet<_> = targets
        .iter()
        .flat_map(|target| target.path.ancestors().skip(1))
        .map(|dir| dir.join("Cargo.toml"))
        .collect();
    let manifests = manifest_paths
        .iter()
        .filter(|path| root.join(path).is_file());
    for input in targets
        .iter()
        .map(|target| &target.path)
        .chain(manifests)
        .chain(&options.cargo_diagnostics)
    {
        let path = root.join(input);
        // Staged inputs can exist only in the index.
        if !path.parent().is_some_and(Path::exists) {
            continue;
        }
        if destinations.contains(&output_identity(&path)?) {
            return Err(format!(
                "output path conflicts with input: {}",
                input.display()
            ));
        }
        if !existing.is_empty() && path.is_file() {
            let handle = same_file::Handle::from_path(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if existing.contains(&handle) {
                return Err(format!(
                    "output path conflicts with input: {}",
                    input.display()
                ));
            }
        }
    }
    Ok(())
}

#[expect(
    clippy::print_stdout,
    reason = "The CLI emits JSON and build status on stdout"
)]
fn execute(mut options: Options) -> Result<i32, String> {
    let root = root()?;
    let baseline = options
        .only_new
        .then(|| discovery::baseline(&root, options.diff.as_deref()))
        .transpose()?;
    let (targets, mut description) = match &baseline {
        Some(base) => (
            base.current.clone(),
            format!("new findings since {}", base.commit),
        ),
        None => targets(&root, &options)?,
    };
    if options.hotspots {
        return crate::hotspots::run(
            &root,
            &targets,
            &description,
            options.top.unwrap_or(20),
            options.json,
        );
    }
    validate_outputs(&root, &targets, &mut options)?;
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
    let mut previous_findings = BTreeMap::new();
    if let Some(base) = &baseline {
        let previous_targets: Vec<_> = base.previous.values().cloned().collect();
        let scanned = scan(
            &root,
            &previous_targets,
            threads,
            false,
            None,
            Some(&base.manifests),
        )?;
        for (path, (findings, _)) in base.previous.keys().zip(scanned) {
            previous_findings.insert(path, findings);
        }
    }
    let mut existing_findings = 0;
    let mut findings = Vec::new();
    let mut sources = BTreeMap::new();
    for (index, (mut items, content)) in scan(
        &root,
        &targets,
        threads,
        options.patch.is_some(),
        cargo_diagnostics.as_ref(),
        None,
    )?
    .into_iter()
    .enumerate()
    {
        if let Some(previous) = previous_findings.get(&targets[index].path) {
            existing_findings += remove_existing(&mut items, previous);
        }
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
    findings.retain(|finding| {
        !options.ignored.contains(finding.pattern_id)
            && options
                .severity
                .as_deref()
                .is_none_or(|limit| threshold(finding.severity, limit))
    });
    let fail_on = if options.strict {
        Some("P2")
    } else {
        options.fail_on.as_deref()
    };
    let exit = if build_succeeded == Some(false) {
        2
    } else {
        i32::from(fail_on.is_some_and(|limit| {
            findings.iter().any(|finding| {
                finding.confidence == Confidence::High && threshold(finding.severity, limit)
            })
        }))
    };
    if let Some(path) = &options.csv {
        report::write(path, &report::csv(&findings)?)?;
    }
    if let Some(path) = &options.markdown {
        report::write(
            path,
            &report::markdown(&findings, count, &description, build_succeeded),
        )?;
    }
    if let Some(path) = &options.patch {
        report::write(path, &report::patch(&findings, &sources)?)?;
    }
    if options.json {
        let mut payload = serde_json::json!({
            "target": description, "scanned_files": count, "total_findings": findings.len(), "findings": findings,
        });
        if let Some(base) = &baseline {
            payload["baseline"] = serde_json::json!({
                "commit": base.commit,
                "existing_findings": existing_findings,
            });
        }
        if let Some(success) = build_succeeded {
            payload["cargo_diagnostics"] = serde_json::json!({ "build_succeeded": success });
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?
        );
        return Ok(exit);
    }
    if let Some(success) = build_succeeded {
        println!("{}", report::build_status(success));
    }
    report::print(
        &findings,
        count,
        &description,
        options.summary_only,
        options.suggest_fixes,
        options.all || options.all_modules,
    );
    if options.annotations {
        report::annotations(&findings, options.suggest_fixes);
    }
    Ok(exit)
}

/// Run the doctor CLI and return the diagnostic or operational exit code.
#[expect(
    clippy::print_stderr,
    reason = "CLI errors go to stderr so stdout remains usable"
)]
pub fn run(args: &[String]) -> i32 {
    let result = if let [command, rest @ ..] = args
        && command == "coverage"
    {
        match rest {
            [] => root().and_then(|root| crate::catalog::run(&root, false)),
            [option] if option == "--json" => {
                root().and_then(|root| crate::catalog::run(&root, true))
            }
            [option] if matches!(option.as_str(), "--help" | "-h") => {
                usage();
                Ok(0)
            }
            _ => Err("coverage accepts only --json".to_owned()),
        }
    } else {
        parse(args).and_then(|options| options.map_or(Ok(0), execute))
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("[ERROR] {error}");
            2
        }
    }
}
