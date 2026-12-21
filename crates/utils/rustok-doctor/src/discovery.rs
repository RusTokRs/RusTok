use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use crate::parse_dev_only_crates;

#[derive(Clone)]
pub(crate) struct Target {
    pub path: PathBuf,
    pub blob: Option<String>,
}

pub(crate) fn git(root: &Path, args: &[impl AsRef<OsStr>]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.iter()
                .map(|arg| arg.as_ref().to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

#[cfg(unix)]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf, String> {
    use std::os::unix::ffi::OsStringExt;
    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| format!("invalid Git path: {error}"))?;
    Ok(PathBuf::from(OsString::from(text)))
}

// A diff against a commit can label an unmerged path as modified, or omit
// it entirely when the working file matches that commit. The index owns
// conflict state, independently of the current contents and diff base.
fn reject_unmerged(root: &Path) -> Result<(), String> {
    let entries = git(root, &["ls-files", "--unmerged", "-z", "--"])?;
    for record in nul_records(&entries) {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or("invalid Git unmerged index record")?;
        let path = path_from_bytes(&record[separator + 1..])?;
        if is_rust_file(&path) || path.ends_with("Cargo.toml") {
            return Err(format!(
                "Unmerged Rust source or Cargo manifest in Git index: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

pub(crate) fn staged(root: &Path) -> Result<Vec<Target>, String> {
    reject_unmerged(root)?;
    let data = git(
        root,
        &[
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--diff-filter=AMTU",
            "-z",
            "--",
        ],
    )?;
    let records: Vec<_> = data
        .split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
        .collect();
    if records.len() % 2 != 0 {
        return Err("invalid Git index diff".to_owned());
    }
    let mut targets = BTreeMap::new();
    for pair in records.as_chunks::<2>().0 {
        let path = path_from_bytes(pair[1])?;
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let metadata = std::str::from_utf8(pair[0]).map_err(|error| error.to_string())?;
        let fields: Vec<_> = metadata.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("invalid Git index diff metadata".to_owned());
        }
        if fields[4] == "U" {
            return Err(format!(
                "Unmerged Rust file in Git index: {}",
                path.display()
            ));
        }
        if matches!(fields[1], "100644" | "100755") {
            targets.insert(
                path.clone(),
                Target {
                    path,
                    blob: Some(fields[3].to_owned()),
                },
            );
        }
    }
    Ok(targets.into_values().collect())
}

pub(crate) fn staged_manifests(
    root: &Path,
    targets: &[Target],
) -> Result<BTreeMap<PathBuf, Target>, String> {
    let ancestors: BTreeSet<_> = targets
        .iter()
        .flat_map(|target| target.path.ancestors().skip(1))
        .map(|dir| dir.join("Cargo.toml"))
        .collect();
    let entries = git(
        root,
        &["ls-files", "--stage", "-z", "--", ":(glob)**/Cargo.toml"],
    )?;
    let mut manifests = BTreeMap::new();
    for record in nul_records(&entries) {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or("invalid Git index record")?;
        let path = path_from_bytes(&record[separator + 1..])?;
        if !ancestors.contains(&path) {
            continue;
        }
        let metadata =
            std::str::from_utf8(&record[..separator]).map_err(|error| error.to_string())?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some(blob), Some("0"), None) => {
                manifests.insert(
                    path.clone(),
                    Target {
                        path,
                        blob: Some(blob.to_owned()),
                    },
                );
            }
            (Some(_), Some(_), Some("0"), None) => {}
            (Some(_), Some(_), Some("1" | "2" | "3"), None) => {
                return Err(format!(
                    "Unmerged Cargo manifest in Git index: {}",
                    path.display()
                ));
            }
            _ => return Err(format!("invalid Git index record for {}", path.display())),
        }
    }
    Ok(manifests)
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
    let mut files = git(
        root,
        &[
            "diff",
            "--name-only",
            "--diff-filter=ACMRT",
            "-z",
            &commit,
            "--",
        ],
    )?;
    if reference.is_none() {
        files.extend(git(
            root,
            &["ls-files", "--others", "--exclude-standard", "-z", "--"],
        )?);
    }
    let mut selected = BTreeSet::new();
    for bytes in files
        .split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
    {
        let path = path_from_bytes(bytes)?;
        if is_rust_file(&path) && is_working_file(root, &path)? {
            selected.insert(path);
        }
    }
    Ok(selected
        .into_iter()
        .map(|path| Target { path, blob: None })
        .collect())
}

pub(crate) struct Baseline {
    pub commit: String,
    pub current: Vec<Target>,
    pub previous: BTreeMap<PathBuf, Target>,
    pub manifests: BTreeMap<PathBuf, Target>,
}

pub(crate) fn baseline(root: &Path, reference: Option<&str>) -> Result<Baseline, String> {
    reject_unmerged(root)?;
    let commit = commit_at(root, reference.unwrap_or("HEAD"))?;
    let changes = git(
        root,
        &[
            "diff",
            "--name-status",
            "--no-color",
            "--find-renames",
            "--diff-filter=ADMRTU",
            "-z",
            &commit,
            "--",
        ],
    )?;
    let mut records = nul_records(&changes);
    let mut selected = BTreeSet::new();
    let mut previous_paths = Vec::new();
    let mut manifests = BTreeSet::new();

    while let Some(status) = records.next() {
        let path = next_git_path(&mut records)?;
        let current = if status.starts_with(b"R") {
            next_git_path(&mut records)?
        } else {
            path.clone()
        };
        for manifest in [&path, &current] {
            if manifest.ends_with("Cargo.toml") {
                manifests.insert(manifest.clone());
            }
        }
        if status == b"D" || !is_rust_file(&current) {
            continue;
        }
        if status == b"U" {
            return Err(format!("Unmerged Rust file: {}", current.display()));
        }
        if !is_working_file(root, &current)? {
            continue;
        }
        if status != b"A" && is_rust_file(&path) {
            previous_paths.push((current.clone(), path));
        }
        selected.insert(current);
    }

    if reference.is_none() {
        let untracked = git(
            root,
            &["ls-files", "--others", "--exclude-standard", "-z", "--"],
        )?;
        for path in nul_records(&untracked) {
            let path = path_from_bytes(path)?;
            if path.ends_with("Cargo.toml") {
                manifests.insert(path);
                continue;
            }
            if is_rust_file(&path) && is_working_file(root, &path)? && selected.insert(path.clone())
            {
                // A path removed from the index can be untracked again
                // while still having a source in the comparison commit.
                previous_paths.push((path.clone(), path));
            }
        }
    }

    // With only unrelated changes or known additions, there is nothing to
    // read from the base. Current files still get their working manifests.
    let mut tree = if previous_paths.is_empty() && manifests.is_empty() {
        BTreeMap::new()
    } else {
        let paths = if manifests.is_empty() {
            baseline_tree_paths(previous_paths.iter().map(|(_, path)| path.as_path()))
        } else {
            None
        };
        source_and_manifests_at(root, &commit, paths.as_ref())?
    };
    let mut previous = BTreeMap::new();
    for (current, base_path) in previous_paths {
        if let Some(base_file) = tree.remove(&base_path) {
            previous.insert(current, base_file);
        }
    }

    let affected = changed_manifest_dirs(root, &tree, manifests)?;
    if !affected.is_empty() {
        // The scanner uses the nearest manifest in each snapshot. A nested
        // manifest present in both snapshots with an unchanged dependency
        // context shields its sources from changes to the enclosing crate.
        let mut boundaries = BTreeSet::new();
        for path in tree.keys().filter(|path| path.ends_with("Cargo.toml")) {
            if let Some(dir) = path.parent()
                && !affected.contains(dir)
                && affected.iter().any(|parent| dir.starts_with(parent))
                && is_working_file(root, path)?
            {
                boundaries.insert(dir);
            }
        }
        for (path, target) in &tree {
            if is_rust_file(path)
                && !selected.contains(path)
                && path
                    .ancestors()
                    .skip(1)
                    .find(|dir| affected.contains(*dir) || boundaries.contains(dir))
                    .is_some_and(|dir| affected.contains(dir))
                && is_working_file(root, path)?
            {
                previous.insert(path.clone(), target.clone());
                selected.insert(path.clone());
            }
        }
    }

    Ok(Baseline {
        commit,
        current: selected
            .into_iter()
            .map(|path| Target { path, blob: None })
            .collect(),
        previous,
        manifests: tree
            .into_iter()
            .filter(|(path, _)| path.ends_with("Cargo.toml"))
            .collect(),
    })
}

fn changed_manifest_dirs(
    root: &Path,
    tree: &BTreeMap<PathBuf, Target>,
    manifests: BTreeSet<PathBuf>,
) -> Result<BTreeSet<PathBuf>, String> {
    let mut reader = SourceReader::new(root);
    let mut changed = BTreeSet::new();
    for path in manifests {
        let current = read_manifest(root, &path)?;
        let previous = tree
            .get(&path)
            .map(|target| reader.read(target))
            .transpose()?;
        let dev_only = |manifest: Option<&str>| {
            manifest
                .map(parse_dev_only_crates)
                .transpose()
                .map_err(|error| format!("{}: {error}", path.display()))
        };
        if dev_only(current.as_deref())? != dev_only(previous.as_deref())?
            && let Some(parent) = path.parent()
        {
            changed.insert(parent.to_path_buf());
        }
    }
    reader.finish()?;
    Ok(changed)
}

pub(crate) fn read_manifest(root: &Path, path: &Path) -> Result<Option<String>, String> {
    if !is_working_file(root, path)? {
        return Ok(None);
    }
    let path = root.join(path);
    fs::read_to_string(&path)
        .map(Some)
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn baseline_tree_paths<'a>(sources: impl Iterator<Item = &'a Path>) -> Option<BTreeSet<PathBuf>> {
    // Limit both command-line size and the amount of pathspec matching that
    // Git needs to do. Large changes use the existing full-tree listing.
    const MAX_PATHS: usize = 128;
    const MAX_ARGUMENT_BYTES: usize = 8 * 1024;
    let mut paths = BTreeSet::new();
    let mut bytes = 0;
    for source in sources {
        let ancestors = source
            .ancestors()
            .skip(1)
            .map(|path| path.join("Cargo.toml"));
        for path in std::iter::once(source.to_path_buf()).chain(ancestors) {
            let len = path.as_os_str().len() + 1;
            if paths.insert(path) {
                bytes += len;
                if paths.len() > MAX_PATHS || bytes > MAX_ARGUMENT_BYTES {
                    return None;
                }
            }
        }
    }
    Some(paths)
}

fn source_and_manifests_at(
    root: &Path,
    commit: &str,
    paths: Option<&BTreeSet<PathBuf>>,
) -> Result<BTreeMap<PathBuf, Target>, String> {
    let tree = if let Some(paths) = paths {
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
        git(root, &args)?
    } else {
        git(root, &["ls-tree", "-r", "-z", "--full-tree", commit])?
    };
    let mut entries = BTreeMap::new();
    for record in nul_records(&tree) {
        let Some(separator) = record.iter().position(|byte| *byte == b'\t') else {
            return Err("invalid Git tree record".to_owned());
        };
        let path = path_from_bytes(&record[separator + 1..])?;
        // A path that used to be a directory can match descendants in
        // ls-tree. Only the exact requested paths are relevant here.
        if paths.is_some_and(|paths| !paths.contains(&path))
            || (!is_rust_file(&path) && !path.ends_with("Cargo.toml"))
        {
            continue;
        }
        let metadata =
            std::str::from_utf8(&record[..separator]).map_err(|error| error.to_string())?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some("blob"), Some(blob), None) => {
                entries.insert(
                    path.clone(),
                    Target {
                        path,
                        blob: Some(blob.to_owned()),
                    },
                );
            }
            (Some("120000"), Some("blob"), Some(_), None) => {}
            _ => return Err(format!("unexpected Git tree record for {}", path.display())),
        }
    }
    Ok(entries)
}

fn nul_records(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
}

fn next_git_path<'a>(records: &mut impl Iterator<Item = &'a [u8]>) -> Result<PathBuf, String> {
    path_from_bytes(records.next().ok_or("missing path in Git diff record")?)
}

fn is_rust_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
}

fn is_working_file(root: &Path, path: &Path) -> Result<bool, String> {
    let file = root.join(path);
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

pub(crate) fn walk(
    root: &Path,
    path: &Path,
    targets: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    if path.is_file() {
        if path.extension().is_some_and(|extension| extension == "rs") {
            targets.insert(path.strip_prefix(root).unwrap_or(path).to_path_buf());
        }
        return Ok(());
    }
    let entries = fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if file_type.is_dir() {
            if !matches!(
                entry.file_name().to_str(),
                Some("target" | "node_modules" | ".git")
            ) {
                walk(root, &entry.path(), targets)?;
            }
        } else if file_type.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "rs")
        {
            targets.insert(
                entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or(&entry.path())
                    .to_path_buf(),
            );
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct Workspace {
    packages: Vec<Package>,
}

#[derive(serde::Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
}

fn workspace_packages(root: &Path) -> Result<Vec<Package>, String> {
    if !root.join("Cargo.toml").is_file() {
        return Ok(Vec::new());
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .current_dir(root)
        .args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ])
        .output()
        .map_err(|error| format!("cannot run cargo metadata: {error}"))?;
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

pub(crate) fn crates(root: &Path, names: &str) -> Result<Vec<PathBuf>, String> {
    let mut packages = BTreeMap::new();
    for package in workspace_packages(root)? {
        let path = package
            .manifest_path
            .parent()
            .ok_or("missing package directory")?;
        packages.insert(path.to_owned(), package.name);
    }
    // Standalone packages can be excluded from the root Cargo workspace.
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
            let path = entry.path();
            if !entry
                .file_type()
                .map_err(|error| format!("{}: {error}", path.display()))?
                .is_dir()
                || packages.contains_key(&path)
            {
                continue;
            }
            let manifest = path.join("Cargo.toml");
            if let Some(content) = read_manifest(root, &manifest)? {
                let document: toml::Table = toml::from_str(&content)
                    .map_err(|error| format!("{}: {error}", manifest.display()))?;
                if let Some(name) = document
                    .get("package")
                    .and_then(|package| package.get("name"))
                    .and_then(toml::Value::as_str)
                {
                    packages.insert(path, name.to_owned());
                }
            }
        }
    }

    let mut selected = BTreeSet::new();
    for name in names.split(',').map(str::trim) {
        if name.is_empty() {
            return Err("--crate requires a comma-separated list of crate names".to_owned());
        }
        let prefixed = format!("rustok-{name}");
        let mut matches: Vec<_> = packages
            .iter()
            .filter(|(_, package)| package.as_str() == name || package.as_str() == prefixed)
            .map(|(path, _)| path)
            .collect();
        if matches.is_empty() {
            matches.extend(
                packages
                    .iter()
                    .filter(|(_, package)| package.contains(name))
                    .map(|(path, _)| path),
            );
        }
        match matches.as_slice() {
            [] => return Err(format!("Could not find crate '{name}'")),
            [path] => {
                selected.insert((*path).clone());
            }
            _ => {
                let paths = matches
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!("Ambiguous crate '{name}': {paths}"));
            }
        }
    }
    Ok(selected.into_iter().collect())
}

/// One lazy batch per reader. Working-tree reads never start Git.
pub(crate) struct SourceReader<'a> {
    root: &'a Path,
    batch: Option<GitBlobBatch>,
}

impl<'a> SourceReader<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self { root, batch: None }
    }

    pub(crate) fn read(&mut self, target: &Target) -> Result<String, String> {
        let result = (|| {
            let bytes = if let Some(blob) = &target.blob {
                self.read_blob(blob, |input| {
                    let mut bytes = Vec::new();
                    input.read_to_end(&mut bytes)?;
                    Ok(bytes)
                })?
            } else {
                fs::read(self.root.join(&target.path)).map_err(|error| error.to_string())?
            };
            String::from_utf8(bytes).map_err(|error| error.to_string())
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
            fs::File::open(self.root.join(&target.path))
                .and_then(|file| consume(&mut BufReader::new(file)))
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
        if self.batch.is_none() {
            self.batch = Some(GitBlobBatch::start(self.root)?);
        }
        self.batch
            .as_mut()
            .ok_or("missing Git batch reader")?
            .read(blob, consume)
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        self.batch.map_or(Ok(()), GitBlobBatch::finish)
    }
}

struct GitBlobBatch {
    child: Option<Child>,
    output: BufReader<ChildStdout>,
}

impl GitBlobBatch {
    fn start(root: &Path) -> Result<Self, String> {
        let mut child = Command::new("git")
            .current_dir(root)
            .args(["cat-file", "--batch"])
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
        })
    }

    fn read<T>(
        &mut self,
        oid: &str,
        consume: impl FnOnce(&mut dyn BufRead) -> io::Result<T>,
    ) -> Result<T, String> {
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
        let mut header = String::new();
        (&mut self.output)
            .take(128)
            .read_line(&mut header)
            .map_err(io_error)?;
        let mut fields = header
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
        // A consumer sees only this blob. Require its entire declared payload
        // before consuming the separator or allowing another request.
        let mut frame = (&mut self.output).take(size);
        let value = consume(&mut frame).map_err(io_error)?;
        if frame.limit() != 0 {
            return Err(format!("incomplete Git blob {oid}"));
        }
        let mut separator = [0];
        self.output.read_exact(&mut separator).map_err(io_error)?;
        if separator != *b"\n" {
            return Err(format!("invalid Git batch separator for blob {oid}"));
        }
        Ok(value)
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
    drop(child.stdin.take());
    // Unread stdout can keep Git blocked. Do not wait unless we stopped
    // the child, or a nonblocking check confirms it has already exited.
    if let Err(error) = child.kill() {
        return match child.try_wait() {
            Ok(Some(_)) => Ok(()), // The child exited before the stop request.
            Ok(None) => Err(format!("cannot stop Git batch reader: {error}")),
            Err(poll_error) => Err(format!(
                "cannot stop Git batch reader: {error}; cannot check exit: {poll_error}"
            )),
        };
    }
    child
        .wait()
        .map(|_| ())
        .map_err(|error| format!("cannot reap Git batch reader: {error}"))
}

fn with_cleanup_context(primary: String, cleanup: Result<(), String>) -> String {
    match cleanup {
        Ok(()) => primary,
        Err(error) => format!("{primary}; Git cleanup also failed: {error}"),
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
