use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use serde::de::{self, Error as _, SeqAccess, Visitor};

use crate::parse_dev_only_crates;

mod index;
pub(crate) use index::{staged, staged_manifests};

#[derive(Clone)]
pub(crate) struct Target {
    pub path: PathBuf,
    pub blob: Option<String>,
}

// Metadata queries return complete byte records, never partial Git selections.
// The actual Git process may use additional memory independently.
const MAX_GIT_STDOUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_GIT_STDERR_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
enum CommandFailure {
    Unavailable(String),
    Exited(String),
    Operational(String),
}

impl CommandFailure {
    fn message(self) -> String {
        match self {
            Self::Unavailable(message) | Self::Exited(message) | Self::Operational(message) => {
                message
            }
        }
    }
}

// Append one physical line while bounding the total retained buffer.
// Consume and report a single extra byte on overflow without retaining
// it. The returned count is relative to this call, not the whole buffer.
pub(crate) fn append_bounded_line(
    input: &mut (impl BufRead + ?Sized),
    record: &mut Vec<u8>,
    limit: usize,
) -> io::Result<usize> {
    let start = record.len();
    if start > limit {
        return Err(io::Error::other("line buffer already exceeds byte limit"));
    }
    loop {
        let available = match input.fill_buf() {
            Ok([]) => return Ok(record.len() - start),
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let remaining = limit - record.len();
        let available = &available[..available.len().min(remaining.saturating_add(1))];
        let count = available
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(available.len(), |index| index + 1);
        let complete = available[count - 1] == b'\n';
        let retained = count.min(remaining);
        let needed = record.len() + retained;
        if needed > record.capacity() {
            let capacity = needed.max(record.capacity().saturating_mul(2)).min(limit);
            record
                .try_reserve_exact(capacity - record.len())
                .map_err(io::Error::other)?;
        }
        record.extend_from_slice(&available[..retained]);
        input.consume(count);
        if count > retained {
            return Ok(record.len() - start + 1);
        }
        if complete {
            return Ok(record.len() - start);
        }
    }
}

fn bounded_command_stream(
    mut input: impl Read,
    label: &str,
    name: &str,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        let count = match input.read(&mut buffer) {
            Ok(0) => return Ok(output),
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("cannot read {label} {name}: {error}")),
        };
        if count > limit - output.len() {
            return Err(format!("{label} {name} exceeds {limit} byte limit"));
        }
        let needed = output.len() + count;
        if needed > output.capacity() {
            let capacity = needed.max(output.capacity().saturating_mul(2)).min(limit);
            output
                .try_reserve_exact(capacity - output.len())
                .map_err(|error| format!("cannot reserve {label} {name}: {error}"))?;
        }
        output.extend_from_slice(&buffer[..count]);
    }
}

fn capture_command(
    command: &mut Command,
    label: &str,
    stdout_limit: usize,
    stderr_limit: usize,
) -> Result<std::process::Output, CommandFailure> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            let message = format!("cannot run {label}: {error}");
            if error.kind() == ErrorKind::NotFound {
                CommandFailure::Unavailable(message)
            } else {
                CommandFailure::Operational(message)
            }
        })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(CommandFailure::Operational(with_command_cleanup_context(
            format!("missing {label} command output pipe"),
            stop_command_child(&mut child, label),
            label,
        )));
    };
    // Drain both streams concurrently. Either reader can report overflow
    // before the other reaches EOF, so terminate and reap the child before
    // joining on the error path rather than waiting for a blocked pipe.
    let captures = std::thread::scope(|scope| {
        // Exactly one result per pipe, even when cancellation stops receiving.
        let (sender, receiver) = std::sync::mpsc::sync_channel(2);
        let pipes: [(&str, usize, Box<dyn Read + Send>); 2] = [
            ("stdout", stdout_limit, Box::new(stdout)),
            ("stderr", stderr_limit, Box::new(stderr)),
        ];
        let mut workers = Vec::new();
        let mut failure = None;
        for (index, (name, limit, pipe)) in pipes.into_iter().enumerate() {
            let sender = sender.clone();
            match std::thread::Builder::new().spawn_scoped(scope, move || {
                sender.send((index, bounded_command_stream(pipe, label, name, limit)))
            }) {
                Ok(worker) => workers.push(worker),
                Err(error) => {
                    failure = Some(format!("cannot start {label} {name} capture: {error}"));
                    break;
                }
            }
        }
        drop(sender);
        let mut captures = [None, None];
        if failure.is_none() {
            for _ in 0..2 {
                match receiver.recv() {
                    Ok((index, Ok(bytes))) => captures[index] = Some(bytes),
                    Ok((_, Err(error))) => {
                        failure = Some(error);
                        break;
                    }
                    Err(error) => {
                        failure = Some(format!("{label} output capture ended early: {error}"));
                        break;
                    }
                }
            }
        }
        let stopped = failure.is_some();
        if let Some(error) = failure.take() {
            failure = Some(with_command_cleanup_context(
                error,
                stop_command_child(&mut child, label),
                label,
            ));
        }
        for worker in workers {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    failure.get_or_insert_with(|| {
                        format!("{label} output capture result lost: {error}")
                    });
                }
                Err(_) => {
                    failure.get_or_insert_with(|| format!("{label} output capture panicked"));
                }
            }
        }
        if let Some(error) = failure {
            return Err(if stopped {
                error
            } else {
                with_command_cleanup_context(error, stop_command_child(&mut child, label), label)
            });
        }
        let [Some(stdout), Some(stderr)] = captures else {
            return Err(with_command_cleanup_context(
                format!("{label} output capture was incomplete"),
                stop_command_child(&mut child, label),
                label,
            ));
        };
        Ok((stdout, stderr))
    })
    .map_err(CommandFailure::Operational)?;
    let status = child.wait().map_err(|error| {
        CommandFailure::Operational(with_command_cleanup_context(
            format!("cannot wait for {label}: {error}"),
            stop_command_child(&mut child, label),
            label,
        ))
    })?;
    Ok(std::process::Output {
        status,
        stdout: captures.0,
        stderr: captures.1,
    })
}

fn run_git(root: &Path, args: &[impl AsRef<OsStr>]) -> Result<Vec<u8>, CommandFailure> {
    let output = capture_command(
        Command::new("git").current_dir(root).args(args),
        "git",
        MAX_GIT_STDOUT_BYTES,
        MAX_GIT_STDERR_BYTES,
    )?;
    if !output.status.success() {
        return Err(CommandFailure::Exited(format!(
            "git {} failed: {}",
            args.iter()
                .map(|arg| arg.as_ref().to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

pub(crate) fn git(root: &Path, args: &[impl AsRef<OsStr>]) -> Result<Vec<u8>, String> {
    run_git(root, args).map_err(CommandFailure::message)
}

// Non-Git directory scans may use cwd, but a failed/bounded capture is
// not evidence that the current directory is outside a repository.
pub(crate) fn git_root(cwd: &Path) -> Result<Option<PathBuf>, String> {
    match run_git(cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(bytes) => path_from_bytes(bytes.strip_suffix(b"\n").unwrap_or(&bytes)).map(Some),
        Err(CommandFailure::Unavailable(_) | CommandFailure::Exited(_)) => Ok(None),
        Err(error) => Err(error.message()),
    }
}

#[cfg(unix)]
fn borrowed_git_path(bytes: &[u8]) -> Result<&Path, String> {
    use std::os::unix::ffi::OsStrExt;
    Ok(Path::new(OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn borrowed_git_path(bytes: &[u8]) -> Result<&Path, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| format!("invalid Git path: {error}"))?;
    Ok(Path::new(text))
}

pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf, String> {
    borrowed_git_path(bytes).map(Path::to_path_buf)
}

// A diff against a commit can label an unmerged path as modified, or omit
// it entirely when the working file matches that commit. The index owns
// conflict state, independently of the current contents and diff base.
fn reject_unmerged(root: &Path) -> Result<(), String> {
    let entries = git(root, &["ls-files", "--unmerged", "-z", "--"])?;
    for record in nul_records(&entries)? {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or("invalid Git unmerged index record")?;
        let path = borrowed_git_path(&record[separator + 1..])?;
        if is_rust_file(path) || path.ends_with("Cargo.toml") {
            return Err(format!(
                "Unmerged Rust source or Cargo manifest in Git index: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn commit_at(root: &Path, reference: &str) -> Result<String, String> {
    let revision = format!("{reference}^{{commit}}");
    String::from_utf8(git(
        root,
        &["rev-parse", "--verify", "--end-of-options", &revision],
    )?)
    .map(|commit| commit.trim().to_owned())
    .map_err(|error| error.to_string())
}

pub(crate) fn changed(root: &Path, reference: Option<&str>) -> Result<Vec<Target>, String> {
    reject_unmerged(root)?;
    let commit = commit_at(root, reference.unwrap_or("HEAD"))?;
    let mut selected = PathSelection::git();
    let mut probe = WorkingFileProbe::new(root);
    // Consume each response independently: the per-command byte cap is
    // not a cap on concatenated output or retained unique paths.
    let mut admit = |files: Vec<u8>| -> Result<(), String> {
        for bytes in nul_records(&files)? {
            let path = borrowed_git_path(bytes)?;
            if is_rust_file(path) && probe.is_file(path)? {
                selected.insert(path)?;
            }
        }
        Ok(())
    };
    admit(git(
        root,
        &[
            "diff",
            "--name-only",
            "--diff-filter=ACMRT",
            "-z",
            &commit,
            "--",
        ],
    )?)?;
    if reference.is_none() {
        admit(git(
            root,
            &["ls-files", "--others", "--exclude-standard", "-z", "--"],
        )?)?;
    }
    Ok(selected.into_targets())
}

pub(crate) struct Baseline {
    pub commit: String,
    pub current: Vec<Target>,
    pub previous: BTreeMap<PathBuf, Target>,
    pub manifests: BTreeMap<PathBuf, Target>,
}

pub(crate) fn baseline(root: &Path, reference: Option<&str>) -> Result<Baseline, String> {
    select_working(root, reference, true)
}

pub(crate) fn changed_hygiene(root: &Path, reference: Option<&str>) -> Result<Vec<Target>, String> {
    Ok(select_working(root, reference, false)?.current)
}

// Both hygiene modes must select the same affected current sources. Only a
// new-findings comparison needs old Rust blobs and their diagnostic context.
fn select_working(
    root: &Path,
    reference: Option<&str>,
    compare_findings: bool,
) -> Result<Baseline, String> {
    reject_unmerged(root)?;
    let commit = commit_at(root, reference.unwrap_or("HEAD"))?;
    let changes = git(
        root,
        &[
            "diff",
            "--name-status",
            "--no-color",
            if compare_findings {
                "--find-renames"
            } else {
                "--no-renames"
            },
            "--diff-filter=ADMRTU",
            "-z",
            &commit,
            "--",
        ],
    )?;
    let mut selected = PathSelection::git();
    let mut probe = WorkingFileProbe::new(root);
    let mut previous_paths = Vec::new();
    let mut manifests = BTreeSet::new();

    {
        let mut records = nul_records(&changes)?;
        while let Some(status) = records.next() {
            // Both names borrow the complete response; a non-rename
            // shares the same path until the retained pair is admitted.
            let path = next_git_path(&mut records)?;
            let current = if status.starts_with(b"R") {
                next_git_path(&mut records)?
            } else {
                path
            };
            for manifest in [path, current] {
                if manifest.ends_with("Cargo.toml") {
                    selected.insert_metadata_path(&mut manifests, manifest)?;
                }
            }
            if status == b"D" || !is_rust_file(current) {
                continue;
            }
            if status == b"U" {
                return Err(format!("Unmerged Rust file: {}", current.display()));
            }
            if !probe.is_file(current)? {
                continue;
            }
            selected.insert(current)?;
            if compare_findings && status != b"A" && is_rust_file(path) {
                selected.reserve_pair(current, path)?;
                previous_paths.push((current.to_path_buf(), path.to_path_buf()));
            }
        }
    }
    // Retain only parsed selections while requesting the next Git stream.
    drop(changes);
    if reference.is_none() {
        let untracked = git(
            root,
            &["ls-files", "--others", "--exclude-standard", "-z", "--"],
        )?;
        for path in nul_records(&untracked)? {
            let path = borrowed_git_path(path)?;
            if path.ends_with("Cargo.toml") {
                selected.insert_metadata_path(&mut manifests, path)?;
                continue;
            }
            if is_rust_file(path) && probe.is_file(path)? {
                let newly_selected = selected.insert(path)?;
                // A path removed from the index can be untracked again
                // while still having a source in the comparison commit.
                if newly_selected && compare_findings {
                    selected.reserve_pair(path, path)?;
                    previous_paths.push((path.to_path_buf(), path.to_path_buf()));
                }
            }
        }
    }

    // Inspect exact changed manifests and old source/ancestor paths before
    // deciding that a wider tree is needed. A version-only manifest edit
    // must not make an unrelated large tree part of comparison admission.
    let mut paths = baseline_tree_paths(
        previous_paths
            .iter()
            .map(|(_, path)| path.as_path())
            .chain(manifests.iter().map(PathBuf::as_path)),
    );
    let mut tree = if paths.as_ref().is_some_and(BTreeSet::is_empty) {
        Vec::new()
    } else {
        tree_at(root, &commit, paths.as_ref())?
    };
    let mut baseline_manifests = tree_manifests(&tree, paths.as_ref(), &mut selected.budget)?;
    let affected = changed_manifest_dirs(
        root,
        &baseline_manifests,
        manifests,
        compare_findings,
        &mut selected.budget,
    )?;
    if !affected.is_empty() && paths.is_some() {
        // Discard the narrow response and its accounted manifest records
        // before requesting the wider listing; never retain both captures.
        for (path, target) in &baseline_manifests {
            selected.budget.release(SelectionBudget::target_entry_bytes(
                path,
                target.blob.as_ref().map_or(0, String::len),
            ));
        }
        drop(baseline_manifests);
        drop(tree);
        paths = None;
        tree = tree_at(root, &commit, None)?;
        baseline_manifests = tree_manifests(&tree, None, &mut selected.budget)?;
    }

    // Only old paths explicitly needed for comparison enter the blob map.
    // Borrow pair paths until expansion completes, then consume them in
    // their original order to preserve rename/reintroduced-path association.
    let mut requested = BTreeSet::new();
    for (_, path) in &previous_paths {
        if !requested.contains(path.as_path()) {
            selected.reserve(std::mem::size_of::<&Path>())?;
            requested.insert(path.as_path());
        }
    }

    // Real nested manifests shield sources when unchanged in both snapshots.
    // Borrow their directory names rather than cloning every ancestor.
    let mut boundaries = BTreeSet::new();
    if !affected.is_empty() {
        for path in baseline_manifests.keys() {
            if let Some(dir) = path.parent()
                && is_nested_unaffected_dir(dir, &affected)
                && probe.is_file(path)?
                && !boundaries.contains(dir)
            {
                selected.reserve(std::mem::size_of::<&Path>())?;
                boundaries.insert(dir);
            }
        }
    }

    let mut old_sources = BTreeMap::new();
    let mut previous = BTreeMap::new();
    for record in nul_records(&tree)? {
        let Some((path, blob)) = regular_tree_entry(record, paths.as_ref())? else {
            continue;
        };
        if !is_rust_file(path) {
            continue;
        }
        if requested.contains(path) {
            selected.budget.reserve_target(path, blob.len())?;
            old_sources.insert(path.to_path_buf(), blob.to_owned());
            continue;
        }
        if !affected.is_empty()
            && !selected.paths.contains(path)
            && path
                .ancestors()
                .skip(1)
                .find(|dir| affected.contains(*dir) || boundaries.contains(dir))
                .is_some_and(|dir| affected.contains(dir))
            && probe.is_file(path)?
        {
            selected.insert(path)?;
            if compare_findings {
                selected.budget.reserve_target_entry(path, blob)?;
                previous.insert(
                    path.to_path_buf(),
                    Target {
                        path: path.to_path_buf(),
                        blob: Some(blob.to_owned()),
                    },
                );
            }
        }
    }
    drop(tree);
    drop(requested);
    drop(boundaries);
    for (current, base_path) in previous_paths {
        if let Some(blob) = old_sources.remove(&base_path) {
            previous.insert(
                current,
                Target {
                    path: base_path,
                    blob: Some(blob),
                },
            );
        }
    }
    Ok(Baseline {
        commit,
        current: selected.into_targets(),
        previous,
        manifests: baseline_manifests,
    })
}

// A directory can shield its sources only when it is not itself affected,
// but has an affected strict ancestor. Walk path components and query the
// ordered set instead of comparing every baseline directory with every
// affected manifest directory.
fn is_nested_unaffected_dir(dir: &Path, affected: &BTreeSet<PathBuf>) -> bool {
    !affected.contains(dir)
        && dir
            .ancestors()
            .skip(1)
            .any(|parent| affected.contains(parent))
}

fn changed_manifest_dirs(
    root: &Path,
    tree: &BTreeMap<PathBuf, Target>,
    manifests: BTreeSet<PathBuf>,
    compare_findings: bool,
    budget: &mut SelectionBudget,
) -> Result<BTreeSet<PathBuf>, String> {
    let mut reader = SourceReader::new(root);
    let mut changed = BTreeSet::new();
    for path in manifests {
        let current = reader.read_working_manifest(&path)?;
        let dev_only = |manifest: &str| {
            parse_dev_only_crates(manifest).map_err(|error| format!("{}: {error}", path.display()))
        };
        let current = current.as_deref().map(dev_only).transpose()?;
        // A malformed old manifest cannot establish unchanged coverage.
        // A current-only scan can review its repair; a baseline comparison
        // must still reject an invalid comparison snapshot.
        let differs = match tree.get(&path) {
            Some(target) if compare_findings => current != Some(dev_only(&reader.read(target)?)?),
            Some(target) => match manifest_context(&mut reader, target)? {
                Some(previous) => current != Some(previous),
                None => true,
            },
            None => current.is_some(),
        };
        if differs && let Some(parent) = path.parent() {
            budget.insert_path(&mut changed, parent)?;
        }
    }
    reader.finish()?;
    Ok(changed)
}

// Invalid previous manifest syntax or encoding cannot prove unchanged
// dependency context. Propagate actual source/Git I/O failures separately.
fn manifest_context(
    reader: &mut SourceReader<'_>,
    target: &Target,
) -> Result<Option<BTreeSet<String>>, String> {
    let Admission::Admitted(bytes) = reader.read_bounded_bytes(target, MAX_MANIFEST_BYTES)? else {
        return Ok(None);
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    Ok(parse_dev_only_crates(text).ok())
}

fn baseline_tree_paths<'a>(sources: impl Iterator<Item = &'a Path>) -> Option<BTreeSet<PathBuf>> {
    // Limit both command-line size and the amount of pathspec matching that
    // Git needs to do. Large changes use the existing full-tree listing.
    const MAX_PATHS: usize = 128;
    const MAX_ARGUMENT_BYTES: usize = 8 * 1024;
    let mut paths = BTreeSet::new();
    let mut bytes = 0;
    // Admit each unique path before copying it. Shared manifest ancestors
    // can occur for every source; reuse one scratch path for those lookups.
    let mut admit = |path: &Path| -> Option<()> {
        if paths.contains(path) {
            return Some(());
        }
        let len = path.as_os_str().len().checked_add(1)?;
        if paths.len() == MAX_PATHS || len > MAX_ARGUMENT_BYTES - bytes {
            return None;
        }
        bytes += len;
        paths.insert(path.to_path_buf());
        Some(())
    };
    let mut manifest = PathBuf::new();
    for source in sources {
        admit(source)?;
        for directory in source.ancestors().skip(1) {
            manifest.clear();
            manifest.push(directory);
            manifest.push("Cargo.toml");
            admit(&manifest)?;
        }
    }
    Some(paths)
}

fn tree_at(
    root: &Path,
    commit: &str,
    paths: Option<&BTreeSet<PathBuf>>,
) -> Result<Vec<u8>, String> {
    if let Some(paths) = paths {
        let mut args = [
            "--literal-pathspecs",
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            commit,
            "--",
        ]
        .map(OsString::from)
        .to_vec();
        args.extend(paths.iter().map(|path| {
            if cfg!(windows) {
                OsString::from(crate::source::report_path(path))
            } else {
                path.as_os_str().to_os_string()
            }
        }));
        git(root, &args)
    } else {
        git(root, &["ls-tree", "-r", "-z", "--full-tree", commit])
    }
}

fn regular_tree_entry<'a>(
    record: &'a [u8],
    paths: Option<&BTreeSet<PathBuf>>,
) -> Result<Option<(&'a Path, &'a str)>, String> {
    let Some(separator) = record.iter().position(|byte| *byte == b'\t') else {
        return Err("invalid Git tree record".to_owned());
    };
    // Both path and blob borrow the complete tree capture. Only retained
    // targets need owned copies, after selection and budget admission.
    let path = borrowed_git_path(&record[separator + 1..])?;
    // A requested path may have been a directory in the base. Only exact
    // requested paths are relevant to a narrow tree query.
    if paths.is_some_and(|paths| !paths.contains(path))
        || (!is_rust_file(path) && !path.ends_with("Cargo.toml"))
    {
        return Ok(None);
    }
    let metadata = std::str::from_utf8(&record[..separator])
        .map_err(|error| format!("invalid UTF-8 in Git tree metadata: {error}"))?;
    let mut fields = metadata.split_ascii_whitespace();
    match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some("100644" | "100755"), Some("blob"), Some(blob), None) => Ok(Some((path, blob))),
        (Some("120000"), Some("blob"), Some(_), None)
        | (Some("160000"), Some("commit"), Some(_), None) => Ok(None),
        _ => Err(format!("unexpected Git tree record for {}", path.display())),
    }
}

fn tree_manifests(
    tree: &[u8],
    paths: Option<&BTreeSet<PathBuf>>,
    budget: &mut SelectionBudget,
) -> Result<BTreeMap<PathBuf, Target>, String> {
    let mut manifests = BTreeMap::new();
    for record in nul_records(tree)? {
        if let Some((path, blob)) = regular_tree_entry(record, paths)?
            && path.ends_with("Cargo.toml")
        {
            budget.reserve_target_entry(path, blob)?;
            manifests.insert(
                path.to_path_buf(),
                Target {
                    path: path.to_path_buf(),
                    blob: Some(blob.to_owned()),
                },
            );
        }
    }
    Ok(manifests)
}

pub(crate) fn nul_records(data: &[u8]) -> Result<impl Iterator<Item = &[u8]>, String> {
    // A successful Git command still has to return complete record
    // framing. Never silently drop empty fields or accept a partial tail.
    let records = if data.is_empty() {
        data
    } else {
        let body = data
            .strip_suffix(b"\0")
            .ok_or("unterminated Git NUL-delimited record")?;
        if body
            .split(|byte| *byte == 0)
            .any(|record| record.is_empty())
        {
            return Err("empty Git NUL-delimited record".to_owned());
        }
        body
    };
    Ok(records
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty()))
}

fn next_git_path<'a>(records: &mut impl Iterator<Item = &'a [u8]>) -> Result<&'a Path, String> {
    borrowed_git_path(records.next().ok_or("missing path in Git diff record")?)
}

fn is_rust_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
}

// Reuse only the transient joined path, never the filesystem metadata.
// Every selection check still inspects the current working snapshot.
struct WorkingFileProbe<'a> {
    root: &'a Path,
    scratch: PathBuf,
}

impl<'a> WorkingFileProbe<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            scratch: PathBuf::new(),
        }
    }

    fn is_file(&mut self, path: &Path) -> Result<bool, String> {
        is_working_file_at(join_path_in(&mut self.scratch, self.root, path))
    }
}

fn is_working_file_at(file: &Path) -> Result<bool, String> {
    match file.symlink_metadata() {
        Ok(metadata) => Ok(metadata.is_file()),
        // An old tree path may now sit below a regular file that replaced
        // its directory. In the working snapshot that path no longer exists.
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

// Selection precedes source and report admission. Bound the accounted
// retained path payloads even when every eventual source is tiny or empty.
const MAX_PATH_SELECTION_BYTES: usize = 32 * 1024 * 1024;

struct SelectionBudget {
    kind: &'static str,
    limit: usize,
    remaining: usize,
}

impl SelectionBudget {
    fn new(limit: usize, kind: &'static str) -> Self {
        Self {
            kind,
            limit,
            remaining: limit,
        }
    }

    fn reserve(&mut self, bytes: usize) -> Result<(), String> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or_else(|| format!("{} selection exceeds {} byte budget", self.kind, self.limit))?;
        Ok(())
    }

    fn release(&mut self, bytes: usize) {
        self.remaining += bytes;
    }

    // A manifest map retains both its path key and the target path, as well
    // as the owned blob identity and the record slots. Charge before cloning.
    fn reserve_target_entry(&mut self, path: &Path, blob: &str) -> Result<(), String> {
        self.reserve(Self::target_entry_bytes(path, blob.len()))
    }

    fn target_entry_bytes(path: &Path, blob_bytes: usize) -> usize {
        std::mem::size_of::<(PathBuf, Target)>()
            .saturating_add(path.as_os_str().len().saturating_mul(2))
            .saturating_add(blob_bytes)
    }

    fn reserve_target(&mut self, path: &Path, blob_bytes: usize) -> Result<(), String> {
        // Charge the final Target slot even while a single-path map is live.
        let bytes = std::mem::size_of::<Target>()
            .saturating_add(path.as_os_str().len())
            .saturating_add(blob_bytes);
        self.reserve(bytes)
    }

    fn reserve_retained_target(&mut self, target: &Target) -> Result<(), String> {
        self.reserve_target(&target.path, target.blob.as_ref().map_or(0, String::len))
    }

    fn insert_path(&mut self, paths: &mut BTreeSet<PathBuf>, path: &Path) -> Result<(), String> {
        if !paths.contains(path) {
            self.reserve(Self::path_bytes(path))?;
            paths.insert(path.to_path_buf());
        }
        Ok(())
    }

    fn path_bytes(path: &Path) -> usize {
        std::mem::size_of::<PathBuf>().saturating_add(path.as_os_str().len())
    }
}

pub(crate) struct PathSelection {
    paths: BTreeSet<PathBuf>,
    budget: SelectionBudget,
}

impl Default for PathSelection {
    fn default() -> Self {
        Self::new(MAX_PATH_SELECTION_BYTES, "filesystem")
    }
}

impl PathSelection {
    fn new(limit: usize, kind: &'static str) -> Self {
        Self {
            paths: BTreeSet::new(),
            budget: SelectionBudget::new(limit, kind),
        }
    }

    fn git() -> Self {
        Self::new(MAX_PATH_SELECTION_BYTES, "Git")
    }

    fn reserve(&mut self, bytes: usize) -> Result<(), String> {
        self.budget.reserve(bytes)
    }

    fn insert(&mut self, path: &Path) -> Result<bool, String> {
        if self.paths.contains(path) {
            return Ok(false);
        }
        // Account target slots, not just PathBuf, for the later Vec.
        let bytes = std::mem::size_of::<Target>().saturating_add(path.as_os_str().len());
        self.reserve(bytes)?;
        self.paths.insert(path.to_path_buf());
        Ok(true)
    }

    fn select(&mut self, root: &Path, path: &Path) -> Result<(), String> {
        self.insert(path.strip_prefix(root).unwrap_or(path))?;
        Ok(())
    }

    fn insert_metadata_path(
        &mut self,
        paths: &mut BTreeSet<PathBuf>,
        path: &Path,
    ) -> Result<(), String> {
        self.budget.insert_path(paths, path)
    }

    // Initial baseline pairs own both paths in addition to the selected
    // target. Retain their charge through the later baseline mapping.
    fn reserve_pair(&mut self, current: &Path, previous: &Path) -> Result<(), String> {
        self.reserve(Self::pending_bytes(current).saturating_add(Self::pending_bytes(previous)))
    }

    fn pending_bytes(path: &Path) -> usize {
        SelectionBudget::path_bytes(path)
    }

    pub(crate) fn into_targets(self) -> Vec<Target> {
        self.paths
            .into_iter()
            .map(|path| Target { path, blob: None })
            .collect()
    }
}

pub(crate) fn walk(root: &Path, path: &Path, selection: &mut PathSelection) -> Result<(), String> {
    if path.is_file() {
        if is_rust_file(path) {
            selection.select(root, path)?;
        }
        return Ok(());
    }
    // Keep only pending paths, not a chain of live ReadDir/DirEntry
    // handles or recursive call frames. The selection set preserves order.
    selection.reserve(PathSelection::pending_bytes(path))?;
    let mut pending = vec![path.to_path_buf()];
    let mut scratch = PathBuf::new();
    while let Some(directory) = pending.pop() {
        let entries = fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("{}: {error}", directory.display()))?;
            let file_type = entry
                .file_type()
                .map_err(|error| format!("{}: {error}", entry.path().display()))?;
            if file_type.is_dir() {
                let name = entry.file_name();
                if !matches!(name.to_str(), Some("target" | "node_modules" | ".git")) {
                    let path = directory.join(name);
                    selection.reserve(PathSelection::pending_bytes(&path))?;
                    pending.push(path);
                }
            } else if file_type.is_file() {
                // Check the final name before joining the full path.
                // Only admitted source paths need retained owned copies.
                let name = entry.file_name();
                let name = Path::new(&name);
                if is_rust_file(name) {
                    let path = join_path_in(&mut scratch, &directory, name);
                    selection.select(root, path)?;
                }
            }
        }
        // The current directory is still retained while its children are
        // enumerated; release its reservation only after enumeration ends.
        selection
            .budget
            .release(PathSelection::pending_bytes(&directory));
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct Workspace {
    packages: PackageInventory,
}

// Borrow unescaped metadata strings from the complete capture. Escaped
// JSON strings are decoded into owned text only for the current record.
#[derive(serde::Deserialize)]
struct Package<'a> {
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(borrow)]
    manifest_path: Cow<'a, str>,
}

fn workspace_packages(root: &Path) -> Result<PackageInventory, String> {
    if !root.join("Cargo.toml").is_file() {
        return Ok(PackageInventory::new(MAX_PACKAGE_INVENTORY_BYTES));
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    workspace_packages_from_command(
        Command::new(cargo).current_dir(root).args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ]),
        MAX_CARGO_METADATA_STDOUT_BYTES,
        MAX_CARGO_METADATA_STDERR_BYTES,
    )
}

// Cargo metadata is a distinct input, with the same conservative capture
// envelope as Git metadata. No partial response can establish a crate list.
const MAX_CARGO_METADATA_STDOUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_CARGO_METADATA_STDERR_BYTES: usize = 1024 * 1024;

fn workspace_packages_from_command(
    command: &mut Command,
    stdout_limit: usize,
    stderr_limit: usize,
) -> Result<PackageInventory, String> {
    let output = capture_command(command, "cargo metadata", stdout_limit, stderr_limit)
        .map_err(CommandFailure::message)?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let workspace: Workspace = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid cargo metadata: {error}"))?;
    Ok(workspace.packages)
}

// The package map has a separate retained-record cost, including entries
// discovered outside Cargo metadata. Charge both discovery paths together.
const MAX_PACKAGE_INVENTORY_BYTES: usize = 32 * 1024 * 1024;

struct PackageInventory {
    packages: BTreeMap<PathBuf, String>,
    budget: SelectionBudget,
}

impl PackageInventory {
    fn new(limit: usize) -> Self {
        Self {
            packages: BTreeMap::new(),
            budget: SelectionBudget::new(limit, "crate inventory"),
        }
    }
}

// Decode the complete captured metadata, but admit package records one
// at a time. Do not retain a second inventory-sized decoded array.
struct PackageInventoryVisitor {
    limit: usize,
}

impl<'de> Visitor<'de> for PackageInventoryVisitor {
    type Value = PackageInventory;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a sequence of Cargo packages")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut inventory = PackageInventory::new(self.limit);
        while let Some(package) = seq.next_element::<Package<'de>>()? {
            let path = Path::new(package.manifest_path.as_ref())
                .parent()
                .ok_or_else(|| A::Error::custom("missing package directory"))?;
            retain_package(
                &mut inventory.packages,
                &mut inventory.budget,
                path,
                &package.name,
            )
            .map_err(A::Error::custom)?;
        }
        Ok(inventory)
    }
}

impl<'de> serde::Deserialize<'de> for PackageInventory {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(PackageInventoryVisitor {
            limit: MAX_PACKAGE_INVENTORY_BYTES,
        })
    }
}

fn package_entry_bytes(path: &Path, name: &str) -> usize {
    std::mem::size_of::<(PathBuf, String)>()
        .saturating_add(path.as_os_str().len())
        .saturating_add(name.len())
}

fn retain_package(
    packages: &mut BTreeMap<PathBuf, String>,
    budget: &mut SelectionBudget,
    path: &Path,
    name: &str,
) -> Result<(), String> {
    if let Some(existing) = packages.get(path) {
        if existing != name {
            return Err(format!("conflicting package names for {}", path.display()));
        }
        return Ok(());
    }
    budget.reserve(package_entry_bytes(path, name))?;
    packages.insert(path.to_owned(), name.to_owned());
    Ok(())
}

pub(crate) fn crates(root: &Path, names: &str) -> Result<Vec<PathBuf>, String> {
    let PackageInventory {
        mut packages,
        mut budget,
    } = workspace_packages(root)?;
    // Standalone packages can be excluded from the root Cargo workspace.
    let mut reader = SourceReader::new(root);
    let mut candidate_path = PathBuf::new();
    let mut manifest_path = PathBuf::new();
    for base in [
        "crates/modules",
        "crates/libs",
        "crates/ui",
        "crates/workers",
        "crates/tools",
        "crates/utils",
        "apps",
    ] {
        let directory = root.join(base);
        if !directory.is_dir() {
            continue;
        }
        let entries = fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("{}: {error}", directory.display()))?;
            if !entry
                .file_type()
                .map_err(|error| format!("{}: {error}", entry.path().display()))?
                .is_dir()
            {
                continue;
            }
            let name = entry.file_name();
            let path = join_path_in(&mut candidate_path, &directory, Path::new(&name));
            if packages.contains_key(path) {
                continue;
            }
            let manifest = join_path_in(&mut manifest_path, path, Path::new("Cargo.toml"));
            if let Some(content) = reader.read_working_manifest(manifest)? {
                let document: toml::Table = toml::from_str(&content)
                    .map_err(|error| format!("{}: {error}", manifest.display()))?;
                if let Some(name) = document
                    .get("package")
                    .and_then(|package| package.get("name"))
                    .and_then(toml::Value::as_str)
                {
                    retain_package(&mut packages, &mut budget, path, name)?;
                }
            }
        }
    }

    let mut selected = BTreeSet::new();
    for name in names.split(',').map(str::trim) {
        if name.is_empty() {
            return Err("--crate requires a comma-separated list of crate names".to_owned());
        }
        selected.insert(resolve_package(&packages, name)?);
    }
    Ok(selected.into_iter().cloned().collect())
}

// Ambiguity remains an error, but an inventory-sized match list is not
// needed to establish it. Preserve the first ten paths in sorted order
// and the exact count, with exact/prefixed matches preferred to substring
// matches regardless of their relative path order.
fn resolve_package<'a>(
    packages: &'a BTreeMap<PathBuf, String>,
    name: &str,
) -> Result<&'a PathBuf, String> {
    const MAX_EXAMPLES: usize = 10;
    for exact in [true, false] {
        let mut count = 0;
        let mut examples = [None; MAX_EXAMPLES];
        for (path, package) in packages {
            let matched = if exact {
                package == name || package.strip_prefix("rustok-") == Some(name)
            } else {
                package.contains(name)
            };
            if matched {
                if count < MAX_EXAMPLES {
                    examples[count] = Some(path);
                }
                count += 1;
            }
        }
        let Some(first) = examples[0] else {
            continue;
        };
        if count == 1 {
            return Ok(first);
        }
        let mut message = format!("Ambiguous crate '{name}': ");
        for (index, path) in examples.into_iter().flatten().enumerate() {
            if index != 0 {
                message.push_str(", ");
            }
            message.push_str(&path.to_string_lossy());
        }
        if count > MAX_EXAMPLES {
            let more = count - MAX_EXAMPLES;
            message.push_str(&format!(", ... ({more} more)"));
        }
        return Err(message);
    }
    Err(format!("Could not find crate '{name}'"))
}

// Relevant Cargo manifests are required metadata. An over-limit current
// manifest cannot establish dependency context and is an operational error.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

pub(crate) enum Admission<T> {
    Admitted(T),
    Skipped(String),
}

fn size_limit(limit: u64) -> String {
    format!("source exceeds {limit} byte limit")
}

// Reject non-regular inputs before opening them, then validate the opened
// handle as well. This is a file-type preflight, not a filesystem lock.
// Following explicit paths to regular files retains existing semantics.
pub(crate) fn open_regular_file(path: &Path, kind: &str) -> io::Result<(fs::File, fs::Metadata)> {
    let regular = |metadata: fs::Metadata| {
        if metadata.is_file() {
            Ok(metadata)
        } else {
            Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("expected a regular {kind} file"),
            ))
        }
    };
    regular(fs::metadata(path)?)?;
    let file = fs::File::open(path)?;
    let metadata = regular(file.metadata()?)?;
    Ok((file, metadata))
}

// Keep filesystem errors typed throughout admission and convert once at the
// SourceReader's existing operator-report boundary.
fn read_working_bounded(path: &Path, limit: u64) -> io::Result<Admission<Vec<u8>>> {
    let (file, metadata) = open_regular_file(path, "source")?;
    read_working_payload(file, metadata.len(), limit)
}

// Metadata is an allocation hint, not proof that the opened file will
// retain that length. Cap both retained bytes and requested capacity as
// it grows, and consume only one extra byte to detect overflow.
fn read_working_payload(
    input: impl Read,
    size_hint: u64,
    limit: u64,
) -> io::Result<Admission<Vec<u8>>> {
    if size_hint > limit {
        return Ok(Admission::Skipped(size_limit(limit)));
    }
    let bound = usize::try_from(limit).map_err(io::Error::other)?;
    let initial = usize::try_from(size_hint).map_err(io::Error::other)?;
    let mut bytes = Vec::new();
    let reserved = bytes.try_reserve_exact(initial);
    reserved.map_err(io::Error::other)?;
    let mut input = input.take(limit.saturating_add(1));
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let count = match input.read(&mut chunk) {
            Ok(0) => return Ok(Admission::Admitted(bytes)),
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if count > bound - bytes.len() {
            return Ok(Admission::Skipped(size_limit(limit)));
        }
        let needed = bytes.len() + count;
        if needed > bytes.capacity() {
            let capacity = needed.max(bytes.capacity().saturating_mul(2)).min(bound);
            bytes
                .try_reserve_exact(capacity - bytes.len())
                .map_err(io::Error::other)?;
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

// Match Path::join semantics while reusing storage for transient paths.
pub(crate) fn join_path_in<'a>(scratch: &'a mut PathBuf, root: &Path, file: &Path) -> &'a Path {
    scratch.clear();
    scratch.push(root);
    scratch.push(file);
    scratch.as_path()
}

fn decode_bounded_text(
    path: &Path,
    bytes: Admission<Vec<u8>>,
) -> Result<Admission<String>, String> {
    match bytes {
        Admission::Admitted(bytes) => String::from_utf8(bytes)
            .map(Admission::Admitted)
            .map_err(|error| format!("{}: {error}", path.display())),
        Admission::Skipped(reason) => Ok(Admission::Skipped(reason)),
    }
}

/// One lazy batch per reader. Working-tree reads never start Git.
pub(crate) struct SourceReader<'a> {
    root: &'a Path,
    batch: Option<GitBlobBatch>,
    working_path: PathBuf,
}

impl<'a> SourceReader<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self {
            root,
            batch: None,
            working_path: PathBuf::new(),
        }
    }

    pub(crate) fn read(&mut self, target: &Target) -> Result<String, String> {
        match self.read_bounded_text(target, MAX_MANIFEST_BYTES)? {
            Admission::Admitted(text) => Ok(text),
            Admission::Skipped(reason) => Err(format!("{}: {reason}", target.path.display())),
        }
    }

    pub(crate) fn read_rust(&mut self, target: &Target) -> Result<Admission<String>, String> {
        match self.read_bounded_text(target, crate::source::MAX_RUST_SOURCE_BYTES)? {
            Admission::Admitted(text) => match crate::source::rust_input_limit(&text) {
                Some(reason) => Ok(Admission::Skipped(reason)),
                None => Ok(Admission::Admitted(text)),
            },
            Admission::Skipped(reason) => Ok(Admission::Skipped(format!(
                "Rust source skipped before lexical and AST checks: {reason}"
            ))),
        }
    }

    pub(crate) fn read_bounded_text(
        &mut self,
        target: &Target,
        limit: u64,
    ) -> Result<Admission<String>, String> {
        let bytes = self.read_bounded_bytes(target, limit)?;
        decode_bounded_text(&target.path, bytes)
    }

    // Manifest lookup treats a missing or nonregular final path as absent.
    // Reuse the reader's joined path for both admission and reading instead
    // of constructing a temporary Target or a second reader.
    pub(crate) fn read_working_manifest(&mut self, path: &Path) -> Result<Option<String>, String> {
        let file = join_path_in(&mut self.working_path, self.root, path);
        if !is_working_file_at(file)? {
            return Ok(None);
        }
        let bytes = read_working_bounded(file, MAX_MANIFEST_BYTES)
            .map_err(|error| format!("{}: working-tree read: {error}", path.display()))?;
        match decode_bounded_text(path, bytes)? {
            Admission::Admitted(text) => Ok(Some(text)),
            Admission::Skipped(reason) => Err(format!("{}: {reason}", path.display())),
        }
    }

    fn read_bounded_bytes(
        &mut self,
        target: &Target,
        limit: u64,
    ) -> Result<Admission<Vec<u8>>, String> {
        let result = (|| {
            if let Some(blob) = &target.blob {
                let value = self.batch()?.read(blob, Some(limit), read_sized_blob)?;
                // A rejected Git frame is still pending. Stop/reap the
                // batch without reading an unbounded payload; a later
                // accepted object opens a fresh lazy batch.
                if matches!(value, Admission::Skipped(_))
                    && let Some(mut batch) = self.batch.take()
                {
                    batch.stop()?;
                }
                Ok(value)
            } else {
                let path = join_path_in(&mut self.working_path, self.root, &target.path);
                read_working_bounded(path, limit)
                    .map_err(|error| format!("working-tree read: {error}"))
            }
        })();
        self.finish_read(target, result)
    }

    pub(crate) fn with_source<T>(
        &mut self,
        target: &Target,
        consume: impl FnOnce(&mut dyn BufRead) -> io::Result<T>,
    ) -> Result<T, String> {
        let result = if let Some(blob) = &target.blob {
            self.read_blob(blob, consume)
        } else {
            let path = join_path_in(&mut self.working_path, self.root, &target.path);
            open_regular_file(path, "source")
                .and_then(|(file, _)| consume(&mut BufReader::new(file)))
                .map_err(|error| error.to_string())
        };
        self.finish_read(target, result)
    }

    fn finish_read<T>(&mut self, target: &Target, result: Result<T, String>) -> Result<T, String> {
        result.map_err(|error| {
            let primary = format!("{}: {error}", target.path.display());
            let cleanup = self.batch.take().map_or(Ok(()), |mut batch| batch.stop());
            with_cleanup_context(primary, cleanup)
        })
    }

    fn read_blob<T>(
        &mut self,
        blob: &str,
        consume: impl FnOnce(&mut dyn BufRead) -> io::Result<T>,
    ) -> Result<T, String> {
        match self.batch()?.read(blob, None, |input, _| consume(input))? {
            Admission::Admitted(value) => Ok(value),
            Admission::Skipped(reason) => Err(reason),
        }
    }

    fn batch(&mut self) -> Result<&mut GitBlobBatch, String> {
        if self.batch.is_none() {
            self.batch = Some(GitBlobBatch::start(self.root)?);
        }
        self.batch
            .as_mut()
            .ok_or("missing Git batch reader".to_owned())
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        self.batch.map_or(Ok(()), GitBlobBatch::finish)
    }
}

// Only used after the batch header has passed the requested size limit.
// Reserve for the declared payload instead of growing the Vec repeatedly.
// The batch reader still requires complete frame consumption.
fn read_sized_blob(input: &mut dyn BufRead, size: u64) -> io::Result<Vec<u8>> {
    let capacity = usize::try_from(size).map_err(io::Error::other)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(capacity)
        .map_err(io::Error::other)?;
    input.read_to_end(&mut bytes)?;
    Ok(bytes)
}

const MAX_GIT_BATCH_HEADER_BYTES: usize = 128;

struct GitBlobBatch {
    child: Option<Child>,
    output: BufReader<ChildStdout>,
    header: String,
}

impl GitBlobBatch {
    fn start(root: &Path) -> Result<Self, String> {
        let mut child = Command::new("git")
            .current_dir(root)
            // Each lazy reader has its own Git pack delta-base cache.
            // Keep a small reusable cache without multiplying Git's
            // default allowance by the number of scanner workers.
            // This applies to this child only, not repository/user config.
            .args(["-c", "core.deltaBaseCacheLimit=8m", "cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("cannot start git cat-file --batch: {error}"))?;
        let Some(output) = child.stdout.take() else {
            return Err(with_cleanup_context(
                "missing git cat-file --batch stdout".to_owned(),
                stop_git_child(&mut child),
            ));
        };
        Ok(Self {
            child: Some(child),
            output: BufReader::new(output),
            header: String::with_capacity(MAX_GIT_BATCH_HEADER_BYTES),
        })
    }

    fn read<T>(
        &mut self,
        oid: &str,
        limit: Option<u64>,
        consume: impl FnOnce(&mut dyn BufRead, u64) -> io::Result<T>,
    ) -> Result<Admission<T>, String> {
        // Only full object IDs from the index/tree go on the batch request stream.
        if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("invalid Git blob object ID".to_owned());
        }
        let io_error = |error| format!("git cat-file --batch: {error}");
        let input = self
            .child
            .as_mut()
            .and_then(|child| child.stdin.as_mut())
            .ok_or("missing Git batch stdin")?;
        writeln!(input, "{oid}").map_err(io_error)?;
        // One bounded header buffer per batch, reused across blob frames.
        self.header.clear();
        (&mut self.output)
            .take(MAX_GIT_BATCH_HEADER_BYTES as u64)
            .read_line(&mut self.header)
            .map_err(io_error)?;
        let mut fields = self
            .header
            .strip_suffix('\n')
            .ok_or("incomplete Git batch header")?
            .split_ascii_whitespace();
        let size = match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some(id), Some("blob"), Some(size), None) if id == oid => size
                .parse::<u64>()
                .map_err(|error| format!("invalid Git blob size: {error}"))?,
            (Some(id), Some("missing"), None, None) if id == oid => {
                return Err(format!("missing Git blob {oid}"));
            }
            _ => return Err(format!("unexpected Git batch header for blob {oid}")),
        };
        if let Some(limit) = limit
            && size > limit
        {
            return Ok(Admission::Skipped(size_limit(limit)));
        }
        // A consumer sees only this blob. Require its entire declared payload
        // before consuming the separator or allowing another request.
        let mut frame = (&mut self.output).take(size);
        let value = consume(&mut frame, size).map_err(io_error)?;
        if frame.limit() != 0 {
            return Err(format!("incomplete Git blob {oid}"));
        }
        let mut separator = [0];
        self.output.read_exact(&mut separator).map_err(io_error)?;
        if separator != *b"\n" {
            return Err(format!("invalid Git batch separator for blob {oid}"));
        }
        Ok(Admission::Admitted(value))
    }

    fn finish(mut self) -> Result<(), String> {
        let mut child = self.child.take().ok_or("missing Git batch process")?;
        drop(child.stdin.take());
        let status = child.wait().map_err(|error| {
            with_cleanup_context(
                format!("cannot wait for Git batch reader: {error}"),
                stop_git_child(&mut child),
            )
        })?;
        if !status.success() {
            return Err(format!("git cat-file --batch failed: {status}"));
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        self.child
            .take()
            .map_or(Ok(()), |mut child| stop_git_child(&mut child))
    }
}

fn stop_git_child(child: &mut Child) -> Result<(), String> {
    stop_command_child(child, "Git")
}

fn stop_command_child(child: &mut Child, label: &str) -> Result<(), String> {
    drop(child.stdin.take());
    // Unread stdout can keep a child blocked. Do not wait unless we stopped
    // the child, or a nonblocking check confirms it has already exited.
    if let Err(error) = child.kill() {
        return match child.try_wait() {
            Ok(Some(_)) => Ok(()), // The child exited before the stop request.
            Ok(None) => Err(format!("cannot stop {label} child: {error}")),
            Err(poll_error) => Err(format!(
                "cannot stop {label} child: {error}; cannot check exit: {poll_error}"
            )),
        };
    }
    child
        .wait()
        .map(|_| ())
        .map_err(|error| format!("cannot reap {label} child: {error}"))
}

fn with_cleanup_context(primary: String, cleanup: Result<(), String>) -> String {
    with_command_cleanup_context(primary, cleanup, "Git")
}

fn with_command_cleanup_context(
    primary: String,
    cleanup: Result<(), String>,
    label: &str,
) -> String {
    match cleanup {
        Ok(()) => primary,
        Err(error) => format!("{primary}; {label} cleanup also failed: {error}"),
    }
}

impl Drop for GitBlobBatch {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            // Drop has no error return; the original operation keeps its
            // result. A broken stderr cannot report its own failure.
            let _stderr_result =
                writeln!(io::stderr().lock(), "[ERROR] Git batch cleanup: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_payload_bounds_growth_beyond_metadata_hint() {
        let data = vec![b'x'; 65537];
        let limit = data.len() as u64;
        for hint in [0, 1, 32768, limit] {
            let mut input = io::Cursor::new(&data);
            let admitted = read_working_payload(&mut input, hint, limit).unwrap();
            let Admission::Admitted(bytes) = admitted else {
                panic!("expected complete payload");
            };
            assert_eq!(bytes, data);
            assert!(bytes.capacity() <= data.len());
            assert_eq!(input.position(), limit);
        }

        let mut input = io::Cursor::new(&data);
        let rejected = read_working_payload(&mut input, 1, 123).unwrap();
        assert!(matches!(rejected, Admission::Skipped(_)));
        assert_eq!(input.position(), 124);

        let mut input = io::Cursor::new(&data);
        let rejected = read_working_payload(&mut input, limit, 123).unwrap();
        assert!(matches!(rejected, Admission::Skipped(_)));
        assert_eq!(input.position(), 0);

        let empty = read_working_payload(io::empty(), 0, 0).unwrap();
        let Admission::Admitted(bytes) = empty else {
            panic!("expected empty payload");
        };
        assert!(bytes.is_empty());
        assert_eq!(bytes.capacity(), 0);
    }

    #[test]
    fn working_file_probe_reuses_paths_without_caching_file_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = Path::new("nested/longer-file.rs");
        let second = Path::new("short.rs");
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join(first), "").unwrap();
        fs::write(root.join(second), "").unwrap();

        let mut probe = WorkingFileProbe::new(root);
        assert!(probe.is_file(first).unwrap());
        assert_eq!(probe.scratch, root.join(first));
        let pointer = probe.scratch.as_os_str().as_encoded_bytes().as_ptr();
        assert!(probe.is_file(second).unwrap());
        assert_eq!(probe.scratch, root.join(second));
        let reused = probe.scratch.as_os_str().as_encoded_bytes().as_ptr();
        assert_eq!(reused, pointer);
        assert!(!probe.is_file(Path::new("missing.rs")).unwrap());
        assert!(!probe.is_file(Path::new("nested")).unwrap());
        assert!(probe.is_file(&root.join(first)).unwrap());

        fs::remove_file(root.join(second)).unwrap();
        assert!(!probe.is_file(second).unwrap());
        fs::create_dir(root.join(second)).unwrap();
        assert!(!probe.is_file(second).unwrap());
        fs::remove_dir(root.join(second)).unwrap();
        fs::write(root.join(second), "").unwrap();
        assert!(!probe.is_file(Path::new("short.rs/child.rs")).unwrap());
        assert!(probe.is_file(second).unwrap());
        #[cfg(unix)]
        {
            fs::remove_file(root.join(second)).unwrap();
            std::os::unix::fs::symlink(first, root.join(second)).unwrap();
            assert!(!probe.is_file(second).unwrap());
        }
    }

    #[test]
    fn working_manifest_reader_reuses_paths_and_preserves_admission() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("nested")).unwrap();
        let first = Path::new("nested/Cargo.toml");
        let second = Path::new("Cargo.toml");
        let content = "[package]\nname = \"example\"\n";
        fs::write(root.join(first), content).unwrap();
        fs::write(root.join(second), content).unwrap();
        let mut reader = SourceReader::new(root);
        let text = reader.read_working_manifest(first).unwrap();
        assert_eq!(text.as_deref(), Some(content));
        let pointer = reader.working_path.as_os_str().as_encoded_bytes().as_ptr();
        let text = reader.read_working_manifest(second).unwrap();
        assert_eq!(text.as_deref(), Some(content));
        assert_eq!(
            reader.working_path.as_os_str().as_encoded_bytes().as_ptr(),
            pointer
        );

        fs::remove_file(root.join(second)).unwrap();
        assert!(reader.read_working_manifest(second).unwrap().is_none());
        fs::create_dir(root.join(second)).unwrap();
        assert!(reader.read_working_manifest(second).unwrap().is_none());
        fs::remove_dir(root.join(second)).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(first, root.join(second)).unwrap();
            assert!(reader.read_working_manifest(second).unwrap().is_none());
            fs::remove_file(root.join(second)).unwrap();
        }
        fs::write(root.join(second), [0xff]).unwrap();
        let error = reader.read_working_manifest(second).unwrap_err();
        assert!(error.starts_with("Cargo.toml:"));
        assert!(error.contains("utf-8"));
        assert!(reader.batch.is_none());
        reader.finish().unwrap();
    }

    #[test]
    fn source_reader_reuses_working_path_across_bounded_and_streaming_reads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("nested")).unwrap();
        let first = Target {
            path: PathBuf::from("nested/longer-file.rs"),
            blob: None,
        };
        let second = Target {
            path: PathBuf::from("short.rs"),
            blob: None,
        };
        fs::write(root.join(&first.path), "first").unwrap();
        fs::write(root.join(&second.path), "second").unwrap();
        let mut reader = SourceReader::new(root);
        assert_eq!(reader.read(&first).unwrap(), "first");
        assert_eq!(reader.working_path, root.join(&first.path));
        let pointer = reader.working_path.as_os_str().as_encoded_bytes().as_ptr();
        let streamed = reader
            .with_source(&second, |input| {
                let mut text = String::new();
                input.read_to_string(&mut text)?;
                Ok(text)
            })
            .unwrap();
        assert_eq!(streamed, "second");
        assert_eq!(reader.working_path, root.join(&second.path));
        assert_eq!(
            reader.working_path.as_os_str().as_encoded_bytes().as_ptr(),
            pointer
        );
        let absolute = Target {
            path: root.join(&first.path),
            blob: None,
        };
        assert_eq!(reader.read(&absolute).unwrap(), "first");
        assert_eq!(reader.working_path, absolute.path);
        assert!(reader.batch.is_none());
        reader.finish().unwrap();
    }

    #[test]
    fn working_readers_require_regular_files_before_consuming() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.rs");
        fs::write(&path, "fn example() {}\n").unwrap();
        let target = Target {
            path: PathBuf::from("source.rs"),
            blob: None,
        };
        let mut reader = SourceReader::new(dir.path());
        assert_eq!(reader.read(&target).unwrap(), "fn example() {}\n");
        assert_eq!(
            reader
                .with_source(&target, |input| {
                    let mut text = String::new();
                    input.read_to_string(&mut text)?;
                    Ok(text)
                })
                .unwrap(),
            "fn example() {}\n"
        );

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let check = |reader: &mut SourceReader<'_>| {
            let error = reader.read(&target).unwrap_err();
            assert!(error.contains("expected a regular source file"), "{error}");
            let error = reader
                .with_source::<()>(&target, |_| panic!("must not consume a non-regular file"))
                .unwrap_err();
            assert!(error.contains("expected a regular source file"), "{error}");
        };
        check(&mut reader);

        #[cfg(unix)]
        {
            fs::remove_dir(&path).unwrap();
            let socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
            check(&mut reader);
            drop(socket);
            fs::remove_file(&path).unwrap();

            // Explicit symlinks to regular files retain their prior behavior.
            fs::write(dir.path().join("regular.rs"), "fn example() {}\n").unwrap();
            std::os::unix::fs::symlink("regular.rs", &path).unwrap();
            assert_eq!(reader.read(&target).unwrap(), "fn example() {}\n");
        }
        reader.finish().unwrap();
    }

    #[test]
    fn baseline_tree_entries_borrow_paths_until_retained() {
        let record = b"100644 blob deadbeef\tnested/file.rs";
        let (path, blob) = regular_tree_entry(record, None).unwrap().unwrap();
        assert_eq!(path, Path::new("nested/file.rs"));
        assert_eq!(blob, "deadbeef");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let start = record.iter().position(|&byte| byte == b'\t').unwrap() + 1;
            let bytes = path.as_os_str().as_bytes();
            assert_eq!(bytes.as_ptr(), record[start..].as_ptr());
            let unusual = b"100644 blob deadbeef\tnested/\xff.rs";
            let (path, _) = regular_tree_entry(unusual, None).unwrap().unwrap();
            assert_eq!(path.as_os_str().as_bytes(), b"nested/\xff.rs");
        }
        let exact = BTreeSet::from([PathBuf::from("nested/other.rs")]);
        assert!(regular_tree_entry(record, Some(&exact)).unwrap().is_none());
        assert!(
            regular_tree_entry(b"100644 blob deadbeef\tnested/readme.md", None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn baseline_tree_skips_nonregular_gitlinks_but_rejects_invalid_types() {
        for record in [
            &b"160000 commit deadbeef\tvendor.rs"[..],
            &b"160000 commit deadbeef\tnested/Cargo.toml"[..],
            &b"120000 blob deadbeef\tsymlink.rs"[..],
        ] {
            assert!(regular_tree_entry(record, None).unwrap().is_none());
        }
        for record in [
            &b"160000 blob deadbeef\tvendor.rs"[..],
            &b"100644 commit deadbeef\tvendor.rs"[..],
        ] {
            assert!(regular_tree_entry(record, None).is_err());
        }
        let (path, blob) = regular_tree_entry(b"100644 blob deadbeef\tsource.rs", None)
            .unwrap()
            .unwrap();
        assert_eq!(path, Path::new("source.rs"));
        assert_eq!(blob, "deadbeef");
    }

    #[test]
    fn nested_manifest_boundary_lookup_uses_exact_ancestors() {
        let mut affected: BTreeSet<_> = (0..1024)
            .map(|index| PathBuf::from(format!("unrelated/{index}")))
            .collect();
        affected.insert(PathBuf::from("owner"));
        affected.insert(PathBuf::from("owner/changed"));
        for (dir, expected) in [
            ("owner", false),
            ("owner/changed", false),
            ("owner/nested", true),
            ("owner/changed/deeper", true),
            ("owner-other/nested", false),
            ("unrelated/1024/nested", false),
            ("unrelated/10/nested", true),
            ("", false),
        ] {
            assert_eq!(
                is_nested_unaffected_dir(Path::new(dir), &affected),
                expected,
                "{dir}"
            );
        }
        affected.insert(PathBuf::new());
        assert!(is_nested_unaffected_dir(Path::new("another"), &affected));
        assert!(!is_nested_unaffected_dir(Path::new("owner"), &affected));
        assert!(!is_nested_unaffected_dir(Path::new(""), &affected));
    }

    #[test]
    fn baseline_manifest_map_accounts_only_retained_entries_and_supports_release() {
        let manifest = Path::new("nested/Cargo.toml");
        let blob = "0123456789abcdef";
        let tree = format!(
            "100644 blob {blob}\tnested/Cargo.toml\0100644 blob {blob}\tnested/source.rs\0120000 blob {blob}\tsymlink/Cargo.toml\0"
        );
        let bytes = SelectionBudget::target_entry_bytes(manifest, blob.len());
        let mut budget = SelectionBudget::new(bytes, "Git");
        let manifests = tree_manifests(tree.as_bytes(), None, &mut budget).unwrap();
        assert_eq!(manifests.len(), 1);
        assert_eq!(manifests[manifest].blob.as_deref(), Some(blob));
        assert_eq!(budget.remaining, 0);
        budget.release(bytes);
        let exact = BTreeSet::from([PathBuf::from("nested/source.rs")]);
        let manifests = tree_manifests(tree.as_bytes(), Some(&exact), &mut budget).unwrap();
        assert!(manifests.is_empty());
        assert_eq!(budget.remaining, bytes);

        let mut insufficient = SelectionBudget::new(bytes - 1, "Git");
        assert!(
            tree_manifests(tree.as_bytes(), None, &mut insufficient)
                .err()
                .unwrap()
                .contains("Git selection exceeds")
        );
    }

    #[test]
    fn git_path_selection_shares_current_targets_and_initial_metadata() {
        let path = Path::new("a.rs");
        let other = Path::new("b.rs");
        let manifest = Path::new("Cargo.toml");
        let target_bytes = std::mem::size_of::<Target>() + path.as_os_str().len();
        let pair_bytes = PathSelection::pending_bytes(path) + PathSelection::pending_bytes(other);
        let manifest_bytes = PathSelection::pending_bytes(manifest);
        let mut selection = PathSelection::new(target_bytes + pair_bytes + manifest_bytes, "Git");
        let mut manifests = BTreeSet::new();
        assert!(selection.insert(path).unwrap());
        assert!(!selection.insert(path).unwrap());
        selection.reserve_pair(path, other).unwrap();
        selection
            .insert_metadata_path(&mut manifests, manifest)
            .unwrap();
        selection
            .insert_metadata_path(&mut manifests, manifest)
            .unwrap();
        assert_eq!(selection.budget.remaining, 0);
        assert!(
            selection
                .insert(other)
                .unwrap_err()
                .contains("Git selection exceeds")
        );
    }

    #[test]
    fn filesystem_walk_preserves_extension_and_directory_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let directories = [
            "nested",
            "dir.rs",
            "target",
            "node_modules",
            ".git",
            "target-extra",
        ];
        for name in directories {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("file.rs"), "").unwrap();
        }
        let files = ["a.rs", "日本語.rs", "upper.RS", ".rs"];
        fs::write(root.join("notes.txt"), "").unwrap();
        fs::write(root.join("file.rs.bak"), "").unwrap();
        for name in files {
            fs::write(root.join(name), "").unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("a.rs", root.join("alias.rs")).unwrap();
            std::os::unix::fs::symlink("nested", root.join("alias-dir")).unwrap();
        }
        let mut selection = PathSelection::default();
        walk(root, root, &mut selection).unwrap();
        let targets: Vec<_> = selection
            .into_targets()
            .into_iter()
            .map(|target| target.path)
            .collect();
        let expected = BTreeSet::from([
            PathBuf::from("target-extra/file.rs"),
            PathBuf::from("a.rs"),
            PathBuf::from("dir.rs/file.rs"),
            PathBuf::from("nested/file.rs"),
            PathBuf::from("日本語.rs"),
        ]);
        assert_eq!(targets, expected.into_iter().collect::<Vec<_>>());
    }

    #[test]
    fn filesystem_selection_budget_charges_unique_targets_and_pending_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a.rs");
        std::fs::write(&file, "").unwrap();
        let target_bytes = std::mem::size_of::<Target>() + "a.rs".len();
        let directory_bytes = PathSelection::pending_bytes(root);
        let mut exact = PathSelection::new(target_bytes + directory_bytes, "filesystem");
        walk(root, root, &mut exact).unwrap();
        assert_eq!(exact.budget.remaining, directory_bytes);
        walk(root, &file, &mut exact).unwrap();
        assert_eq!(exact.budget.remaining, directory_bytes);
        assert_eq!(exact.into_targets()[0].path, Path::new("a.rs"));

        let mut insufficient = PathSelection::new(target_bytes + directory_bytes - 1, "filesystem");
        assert!(
            walk(root, root, &mut insufficient)
                .unwrap_err()
                .contains("filesystem selection exceeds")
        );
        let mut too_small = PathSelection::new(directory_bytes - 1, "filesystem");
        assert!(
            walk(root, root, &mut too_small)
                .unwrap_err()
                .contains("filesystem selection exceeds")
        );
        let mut across_roots = PathSelection::new(target_bytes, "filesystem");
        walk(root, &file, &mut across_roots).unwrap();
        let second = root.join("b.rs");
        std::fs::write(&second, "").unwrap();
        assert!(
            walk(root, &second, &mut across_roots)
                .unwrap_err()
                .contains("filesystem selection exceeds")
        );
    }

    #[test]
    fn working_diff_paths_borrow_rename_fields_and_reject_missing_path() {
        let data = b"R100\0old name.rs\0new name.rs\0M\0src/lib.rs\0";
        let mut records = nul_records(data).unwrap();
        assert_eq!(records.next(), Some(&b"R100"[..]));
        let old = next_git_path(&mut records).unwrap();
        let new = next_git_path(&mut records).unwrap();
        assert_eq!(old, Path::new("old name.rs"));
        assert_eq!(new, Path::new("new name.rs"));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert_eq!(old.as_os_str().as_bytes().as_ptr(), data[5..].as_ptr());
            assert_eq!(new.as_os_str().as_bytes().as_ptr(), data[17..].as_ptr());
        }
        assert_eq!(records.next(), Some(&b"M"[..]));
        assert_eq!(
            next_git_path(&mut records).unwrap(),
            Path::new("src/lib.rs")
        );
        assert_eq!(
            next_git_path(&mut records).unwrap_err(),
            "missing path in Git diff record"
        );
    }

    #[test]
    fn git_nul_records_require_complete_nonempty_fields() {
        assert_eq!(nul_records(b"").unwrap().count(), 0);
        assert_eq!(
            nul_records(b"M\0path\twith\nnewline.rs\0\xff.rs\0")
                .unwrap()
                .collect::<Vec<_>>(),
            vec![&b"M"[..], &b"path\twith\nnewline.rs"[..], &b"\xff.rs"[..]]
        );
        for input in [&b"missing-terminator"[..], &b"M\0truncated"[..]] {
            assert!(
                nul_records(input)
                    .err()
                    .unwrap()
                    .contains("unterminated Git NUL-delimited record")
            );
        }
        for input in [
            &b"\0"[..],
            &b"\0path\0"[..],
            &b"M\0\0path\0"[..],
            &b"path\0\0"[..],
        ] {
            assert!(
                nul_records(input)
                    .err()
                    .unwrap()
                    .contains("empty Git NUL-delimited record")
            );
        }
    }

    #[test]
    fn bounded_git_stream_admits_exact_binary_records_and_rejects_extra_byte() {
        let data = b"a\0b\0";
        assert_eq!(
            bounded_command_stream(data.as_slice(), "git", "stdout", 4).unwrap(),
            data
        );
        assert!(
            bounded_command_stream(data.as_slice(), "git", "stdout", 3)
                .unwrap_err()
                .contains("git stdout exceeds 3 byte limit")
        );
        assert!(
            bounded_command_stream(&b""[..], "git", "stderr", 0)
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn git_command_capture_keeps_both_streams_and_stops_either_overflow() {
        let output = capture_command(
            Command::new("sh").args(["-c", "printf 'abc'; printf 'de' >&2"]),
            "git",
            3,
            2,
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"abc");
        assert_eq!(output.stderr, b"de");
        let output = capture_command(
            Command::new("sh").args([
                "-c",
                "head -c 131072 /dev/zero >&2; exec head -c 131072 /dev/zero",
            ]),
            "git",
            131072,
            131072,
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 131072);
        assert_eq!(output.stderr.len(), 131072);
        // After emitting a limit violation, the child remains alive with
        // both pipes open. The capture must stop/reap it before joining.
        for (script, stream) in [
            ("printf 'abcd'; exec sleep 5", "stdout"),
            ("printf 'abc' >&2; exec sleep 5", "stderr"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let pid_file = dir.path().join("pid");
            let script = format!("printf '%s' \"$$\" > \"$1\"; {script}");
            let mut command = Command::new("sh");
            command.args(["-c", &script, "sh"]).arg(&pid_file);
            let failure = capture_command(&mut command, "git", 3, 2).unwrap_err();
            assert!(matches!(failure, CommandFailure::Operational(_)));
            assert!(failure.message().contains(&format!("git {stream} exceeds")));
            let pid = std::fs::read_to_string(pid_file).unwrap();
            assert!(!Path::new("/proc").join(pid).exists());
        }
    }

    #[test]
    fn crate_resolution_limits_ambiguity_examples_and_preserves_exact_priority() {
        let mut packages: BTreeMap<_, _> = (0..12)
            .map(|index| {
                (
                    PathBuf::from(format!("candidate-{index:02}")),
                    format!("rustok-example-{index:02}"),
                )
            })
            .collect();
        packages.insert(PathBuf::from("candidate-11"), "rustok-example".to_owned());
        assert_eq!(
            resolve_package(&packages, "example").unwrap(),
            Path::new("candidate-11")
        );
        let error = resolve_package(&packages, "exampl").unwrap_err();
        assert!(error.contains("candidate-00"));
        assert!(error.contains("candidate-09"));
        assert!(!error.contains("candidate-10"));
        assert!(!error.contains("candidate-11"));
        assert!(error.ends_with("(2 more)"));
        packages.insert(PathBuf::from("exact"), "example".to_owned());
        assert_eq!(
            resolve_package(&packages, "example").unwrap_err(),
            "Ambiguous crate 'example': candidate-11, exact"
        );
        assert_eq!(
            resolve_package(&packages, "missing").unwrap_err(),
            "Could not find crate 'missing'"
        );
        assert_eq!(
            resolve_package(&packages, "rustok-example").unwrap(),
            Path::new("candidate-11")
        );
        let exactly_ten: BTreeMap<_, _> = (0..10)
            .map(|index| {
                (
                    PathBuf::from(format!("p{index}")),
                    format!("rustok-unique-{index}"),
                )
            })
            .collect();
        assert_eq!(
            resolve_package(&exactly_ten, "unique").unwrap_err(),
            "Ambiguous crate 'unique': p0, p1, p2, p3, p4, p5, p6, p7, p8, p9"
        );
        let prefixed = BTreeMap::from([
            (PathBuf::from("a"), "rustok-é".to_owned()),
            (PathBuf::from("b"), "rustok-rustok-é".to_owned()),
            (PathBuf::from("c"), "other-é".to_owned()),
        ]);
        assert_eq!(resolve_package(&prefixed, "é").unwrap(), Path::new("a"));
        assert_eq!(
            resolve_package(&prefixed, "rustok-é").unwrap_err(),
            "Ambiguous crate 'rustok-é': a, b"
        );
    }

    #[test]
    fn package_inventory_charges_unique_entries_and_rejects_conflicting_names() {
        let first = Path::new("workspace/alpha");
        let second = Path::new("standalone/beta");
        let first_bytes = package_entry_bytes(first, "alpha");
        let second_bytes = package_entry_bytes(second, "beta");
        let mut packages = BTreeMap::new();
        let mut budget = SelectionBudget::new(first_bytes + second_bytes, "crate inventory");

        retain_package(&mut packages, &mut budget, first, "alpha").unwrap();
        retain_package(&mut packages, &mut budget, first, "alpha").unwrap();
        assert_eq!(budget.remaining, second_bytes);
        let error = retain_package(&mut packages, &mut budget, first, "other").unwrap_err();
        assert!(error.contains("conflicting package names"));
        assert_eq!(budget.remaining, second_bytes);
        assert_eq!(packages[first], "alpha");

        retain_package(&mut packages, &mut budget, second, "beta").unwrap();
        assert_eq!(budget.remaining, 0);
        assert_eq!(packages.len(), 2);
        let error =
            retain_package(&mut packages, &mut budget, Path::new("extra"), "extra").unwrap_err();
        assert!(error.contains("crate inventory selection exceeds"));
        assert_eq!(packages.len(), 2);

        let mut packages = BTreeMap::new();
        let mut insufficient = SelectionBudget::new(first_bytes - 1, "crate inventory");
        assert!(retain_package(&mut packages, &mut insufficient, first, "alpha").is_err());
        assert!(packages.is_empty());
    }

    #[test]
    fn cargo_metadata_fields_borrow_plain_strings_and_decode_escaped_strings() {
        let plain = r#"{"name":"demo","manifest_path":"nested/Cargo.toml"}"#;
        let package: Package<'_> = serde_json::from_str(plain).unwrap();
        assert!(matches!(package.name, Cow::Borrowed("demo")));
        assert!(matches!(
            package.manifest_path,
            Cow::Borrowed("nested/Cargo.toml")
        ));

        let escaped = r#"{"name":"d\u0065mo","manifest_path":"nested\/Cargo.toml"}"#;
        let package: Package<'_> = serde_json::from_str(escaped).unwrap();
        assert!(matches!(&package.name, Cow::Owned(_)));
        assert!(matches!(&package.manifest_path, Cow::Owned(_)));
        assert_eq!(package.name, "demo");
        let path = Path::new(package.manifest_path.as_ref());
        assert_eq!(path, Path::new("nested/Cargo.toml"));

        let metadata = format!(r#"{{"packages":[{plain},{escaped}]}}"#);
        let workspace: Workspace = serde_json::from_str(&metadata).unwrap();
        let inventory = workspace.packages;
        assert_eq!(inventory.packages.len(), 1);
        assert_eq!(inventory.packages[Path::new("nested")], "demo");
        let charged = package_entry_bytes(Path::new("nested"), "demo");
        assert_eq!(
            inventory.budget.remaining,
            MAX_PACKAGE_INVENTORY_BYTES - charged
        );

        let wrong_type = r#"{"packages":[{"name":"demo","manifest_path":42}]}"#;
        assert!(serde_json::from_str::<Workspace>(wrong_type).is_err());
    }

    #[test]
    fn cargo_metadata_admits_packages_during_sequence_decoding() {
        let metadata = r#"[{"name":"a","manifest_path":"one/Cargo.toml"},{"name":"a","manifest_path":"one/Cargo.toml"},{"name":"b","manifest_path":"two/Cargo.toml"}]"#;
        let first = package_entry_bytes(Path::new("one"), "a");
        let second = package_entry_bytes(Path::new("two"), "b");
        let limit = first + second;
        let decode = |data: &str, limit| {
            let mut decoder = serde_json::Deserializer::from_str(data);
            let visitor = PackageInventoryVisitor { limit };
            let inventory = de::Deserializer::deserialize_seq(&mut decoder, visitor)?;
            decoder.end()?;
            Ok::<_, serde_json::Error>(inventory)
        };
        let inventory = decode(metadata, limit).unwrap();
        assert_eq!(inventory.packages.len(), 2);
        assert_eq!(inventory.packages[Path::new("one")], "a");
        assert_eq!(inventory.packages[Path::new("two")], "b");
        assert_eq!(inventory.budget.remaining, 0);

        let error = decode(metadata, limit - 1).err().unwrap();
        let message = error.to_string();
        assert!(message.contains("crate inventory selection exceeds"));
        let conflict = metadata.replace(r#""name":"b""#, r#""name":"c""#);
        let conflict = conflict.replace("two/Cargo.toml", "one/Cargo.toml");
        let error = decode(&conflict, limit).err().unwrap();
        assert!(error.to_string().contains("conflicting package names"));
        let malformed = format!("{metadata} trailing");
        assert!(decode(&malformed, limit).is_err());

        let workspace = format!(r#"{{"packages":{metadata},"ignored":true}}"#);
        let workspace: Workspace = serde_json::from_str(&workspace).unwrap();
        assert_eq!(workspace.packages.packages, inventory.packages);
        let duplicate = r#"{"packages":[],"packages":[]}"#;
        assert!(serde_json::from_str::<Workspace>(duplicate).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cargo_metadata_requires_complete_bounded_capture() {
        let metadata = r#"{"packages":[{"name":"demo","manifest_path":"/demo/Cargo.toml"}]}"#;
        let command = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script, "sh", metadata]);
            command
        };
        let mut exact = command("printf '%s' \"$1\"");
        let inventory = workspace_packages_from_command(&mut exact, metadata.len(), 0).unwrap();
        assert_eq!(inventory.packages.len(), 1);
        assert_eq!(inventory.packages[Path::new("/demo")], "demo");

        for (script, stdout, stderr, expected) in [
            (
                "printf '%s' \"$1\"",
                metadata.len() - 1,
                0,
                "cargo metadata stdout exceeds",
            ),
            (
                "printf '%s' \"$1\"; printf x >&2",
                metadata.len(),
                0,
                "cargo metadata stderr exceeds",
            ),
            ("printf '{'", 16, 0, "invalid cargo metadata"),
            (
                "printf 'failed' >&2; exit 1",
                0,
                16,
                "cargo metadata failed",
            ),
        ] {
            let error = workspace_packages_from_command(&mut command(script), stdout, stderr)
                .err()
                .expect("invalid capture must not produce a crate list");
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn git_batch_stop_reaps_live_and_already_exited_children() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]).unwrap();
        for exited in [false, true] {
            let mut batch = GitBlobBatch::start(dir.path()).unwrap();
            let mut child = batch.child.take().unwrap();
            if exited {
                drop(child.stdin.take());
                assert!(child.wait().unwrap().success());
            }
            stop_git_child(&mut child).unwrap();
            assert!(child.try_wait().unwrap().is_some());
        }
    }

    #[test]
    fn bounded_git_blob_reads_reserve_declared_payload_and_recover_after_skip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]).unwrap();
        let mut reader = SourceReader::new(root);
        for size in [0, 127, 8192, 65537] {
            let expected = vec![b'x'; size];
            fs::write(root.join("source.rs"), &expected).unwrap();
            let oid = git(root, &["hash-object", "-w", "--no-filters", "source.rs"]).unwrap();
            let target = Target {
                path: PathBuf::from("source.rs"),
                blob: Some(std::str::from_utf8(&oid).unwrap().trim().to_owned()),
            };
            if size > 0 {
                let limit = size as u64 - 1;
                let skipped = reader.read_bounded_bytes(&target, limit).unwrap();
                assert!(matches!(skipped, Admission::Skipped(_)));
                assert!(reader.batch.is_none());
            }
            let admitted = reader.read_bounded_bytes(&target, size as u64).unwrap();
            let Admission::Admitted(bytes) = admitted else {
                panic!("expected exact-size payload");
            };
            assert_eq!(bytes, expected);
            assert_eq!(bytes.capacity(), Vec::<u8>::with_capacity(size).capacity());
        }
        reader.finish().unwrap();
    }

    #[test]
    fn git_batch_reuses_bounded_header_storage_across_blob_frames() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]).unwrap();
        let mut batch = GitBlobBatch::start(root).unwrap();
        let capacity = batch.header.capacity();
        assert!(capacity >= MAX_GIT_BATCH_HEADER_BYTES);
        let pointer = batch.header.as_ptr();
        for text in ["", "fn example() {}\n", "日本語🦀\r\n", ""] {
            fs::write(root.join("source.rs"), text).unwrap();
            let oid = git(root, &["hash-object", "-w", "--no-filters", "source.rs"]).unwrap();
            let oid = std::str::from_utf8(&oid).unwrap().trim();
            let result = batch
                .read(oid, Some(1024), |input, _| {
                    let mut content = String::new();
                    input.read_to_string(&mut content)?;
                    Ok(content)
                })
                .unwrap();
            let Admission::Admitted(content) = result else {
                panic!("expected admitted blob");
            };
            assert_eq!(content, text);
            assert_eq!(batch.header.capacity(), capacity);
            assert_eq!(batch.header.as_ptr(), pointer);
            assert!(batch.header.starts_with(oid));
            assert!(batch.header.ends_with('\n'));
        }
        batch.finish().unwrap();
    }

    #[test]
    fn git_batch_consumer_error_aborts_unread_frame() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]).unwrap();
        let path = PathBuf::from("src.rs");
        let text = "const DATA: &str = \"example\";\n".repeat(8192);
        fs::write(dir.path().join(&path), &text).unwrap();
        let oid = git(dir.path(), &["hash-object", "-w", "src.rs"]).unwrap();
        let target = Target {
            path,
            blob: Some(String::from_utf8(oid).unwrap().trim().to_owned()),
        };
        let mut reader = SourceReader::new(dir.path());
        let error = reader
            .with_source(&target, |_| {
                Err::<(), _>(io::Error::other("consumer failed"))
            })
            .unwrap_err();
        assert_eq!(error, "src.rs: git cat-file --batch: consumer failed");
        assert!(reader.batch.is_none());
        assert_eq!(reader.read(&target).unwrap(), text);
        reader.finish().unwrap();
    }

    #[test]
    fn git_batch_cleanup_does_not_replace_primary_error() {
        let primary = "src/lib.rs: incomplete Git blob";
        assert_eq!(with_cleanup_context(primary.to_owned(), Ok(())), primary);
        assert_eq!(
            with_cleanup_context(primary.to_owned(), Err("cannot stop child".to_owned())),
            "src/lib.rs: incomplete Git blob; Git cleanup also failed: cannot stop child"
        );
    }

    #[test]
    fn targeted_baseline_paths_charge_unique_shared_ancestors_at_exact_limits() {
        let sources: Vec<_> = (0..127)
            .map(|index| PathBuf::from(format!("{index}.rs")))
            .collect();
        let repeated = sources.iter().chain(&sources).map(PathBuf::as_path);
        let paths = baseline_tree_paths(repeated).unwrap();
        assert_eq!(paths.len(), 128);
        assert!(paths.contains(Path::new("Cargo.toml")));
        let extra = Path::new("extra.rs");
        let over = sources.iter().map(PathBuf::as_path).chain([extra]);
        assert!(baseline_tree_paths(over).is_none());

        let exact = PathBuf::from("x".repeat(8177) + ".rs");
        let repeated = [exact.as_path(), exact.as_path()].into_iter();
        let paths = baseline_tree_paths(repeated).unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&exact));
        let too_long = PathBuf::from("x".repeat(8178) + ".rs");
        assert!(baseline_tree_paths([too_long.as_path()].into_iter()).is_none());
    }

    #[test]
    fn targeted_baseline_paths_are_bounded_and_include_all_manifest_ancestors() {
        let sources = [
            Path::new("outer/nested/src/first.rs"),
            Path::new("outer/nested/src/second.rs"),
        ];
        let paths = baseline_tree_paths(sources.into_iter()).unwrap();
        let expected = [
            "Cargo.toml",
            "outer/Cargo.toml",
            "outer/nested/Cargo.toml",
            "outer/nested/src/Cargo.toml",
            "outer/nested/src/first.rs",
            "outer/nested/src/second.rs",
        ]
        .map(PathBuf::from);
        assert_eq!(paths, BTreeSet::from(expected));

        let many: Vec<_> = (0..128)
            .map(|i| PathBuf::from(format!("src/{i}.rs")))
            .collect();
        assert!(baseline_tree_paths(many.iter().map(PathBuf::as_path)).is_none());
        let long = PathBuf::from("a".repeat(8192) + ".rs");
        assert!(baseline_tree_paths(std::iter::once(long.as_path())).is_none());
    }
}
