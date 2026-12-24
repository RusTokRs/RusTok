use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    process::{ProcessError, run_process},
    tool::PinnedTool,
};
use rustok_modules::{ModuleBuildDependencyPolicy, ModuleBuildRequest};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_MANIFEST_COUNT: usize = 256;
const MAX_LOCK_PACKAGES: usize = 4_096;
const MAX_LOCK_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LOCK_DEPENDENCIES: usize = 32_768;
const MAX_LOCK_TEXT_BYTES: usize = 512;

/// The outcome of the worker-side source and dependency-policy preflight.
///
/// Policy denials are terminal facts about immutable source. I/O failures stay
/// distinct so the delivery path may retry a worker whose mounted source is
/// temporarily unavailable.
#[derive(Debug, thiserror::Error)]
pub enum SourcePolicyError {
    #[error("source dependency policy denied")]
    DependencyPolicyDenied,
    #[error("build script execution denied by policy")]
    BuildScriptDenied,
    #[error("native link denied by dependency policy")]
    NativeLinkDenied,
    #[error("internal source policy failure: {0}")]
    Internal(String),
}

/// Fail-closed result of an image-owned `cargo metadata --locked --offline`
/// invocation. No source-controlled executable or Cargo configuration chooses
/// this command or its cache directory.
#[derive(Debug, thiserror::Error)]
pub enum CargoMetadataError {
    #[error("cargo metadata dependency policy denied")]
    DependencyPolicyDenied,
    #[error("cargo metadata build script denied by policy")]
    BuildScriptDenied,
    #[error("cargo metadata native link denied by policy")]
    NativeLinkDenied,
    #[error("cargo metadata resource limit exceeded")]
    ResourceLimit,
    #[error("cargo metadata network policy denied")]
    NetworkPolicyDenied,
    #[error("internal cargo metadata failure: {0}")]
    Internal(String),
}

/// Fixed Cargo tool and verified offline dependency cache used exclusively for
/// metadata inspection. A scoped materializer may supply a fresh job-local
/// cache, but Cargo remains forced offline in this worker process.
#[derive(Debug)]
pub struct CargoMetadataInspector {
    cargo: PinnedTool,
    rustc: PinnedTool,
    cargo_home: PathBuf,
}

impl CargoMetadataInspector {
    pub fn new(
        cargo_path: PathBuf,
        cargo_digest: String,
        rustc_path: PathBuf,
        rustc_digest: String,
        cargo_home: PathBuf,
    ) -> Result<Self, String> {
        let cargo = PinnedTool::new(cargo_path, cargo_digest, "module build Cargo")?;
        let rustc = PinnedTool::new(rustc_path, rustc_digest, "module build rustc")?;
        validate_directory(&cargo_home, "module build Cargo home")?;
        let cargo_home = fs::canonicalize(cargo_home)
            .map_err(|_| "module build Cargo home cannot be canonicalized")?;
        validate_offline_cargo_home(&cargo_home)?;
        Ok(Self {
            cargo,
            rustc,
            cargo_home,
        })
    }

    pub(crate) fn check_tool(&self) -> Result<(), String> {
        self.cargo.check()?;
        self.rustc.check()
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.check_tool().is_ok() && validate_offline_cargo_home(&self.cargo_home).is_ok()
    }

    pub(crate) fn cargo_digest(&self) -> &str {
        self.cargo.digest()
    }

    pub(crate) fn rustc_digest(&self) -> &str {
        self.rustc.digest()
    }

    pub(crate) fn rustc_path(&self) -> &Path {
        self.rustc.path()
    }

    pub async fn inspect(
        &self,
        source_dir: &Path,
        request: &ModuleBuildRequest,
        cargo_home: &Path,
        home_dir: &Path,
        target_dir: &Path,
        deadline: Instant,
    ) -> Result<(), CargoMetadataError> {
        validate_offline_cargo_home(cargo_home).map_err(CargoMetadataError::Internal)?;
        validate_directory(home_dir, "module build metadata home")
            .map_err(CargoMetadataError::Internal)?;
        validate_directory(target_dir, "module build metadata target")
            .map_err(CargoMetadataError::Internal)?;
        reject_cargo_config(source_dir).map_err(|_| {
            CargoMetadataError::Internal(
                "Cargo project configuration changed after preflight".into(),
            )
        })?;
        let locked = read_verified_lock(source_dir, request).map_err(|_| {
            CargoMetadataError::Internal("verified Cargo.lock unavailable before metadata".into())
        })?;
        self.check_tool().map_err(CargoMetadataError::Internal)?;
        let mut version = Command::new(self.rustc.path());
        version
            .current_dir(home_dir)
            .env_clear()
            .env("HOME", home_dir)
            .arg("--version");
        let observed = run_process(&mut version, None, deadline, 4096)
            .await
            .map_err(|_| CargoMetadataError::Internal("pinned rustc version unavailable".into()))?;
        let text = std::str::from_utf8(&observed.stdout)
            .map_err(|_| CargoMetadataError::Internal("pinned rustc version malformed".into()))?;
        let mut fields = text.split_ascii_whitespace();
        if !observed.status.success()
            || fields.next() != Some("rustc")
            || fields.next() != Some(request.toolchain.rust_toolchain.as_str())
        {
            return Err(CargoMetadataError::Internal(
                "pinned rustc version does not match immutable request".into(),
            ));
        }
        self.check_tool().map_err(CargoMetadataError::Internal)?;
        let mut command = Command::new(self.cargo.path());
        command
            .current_dir(source_dir)
            .env_clear()
            .env("CARGO_HOME", cargo_home)
            .env("RUSTC", self.rustc.path())
            .env("HOME", home_dir)
            .env("CARGO_TARGET_DIR", target_dir)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_TERM_COLOR", "never")
            .env("RUSTUP_TOOLCHAIN", &request.toolchain.rust_toolchain)
            .args(["metadata", "--format-version", "1", "--locked", "--offline"]);
        let output = run_process(&mut command, None, deadline, request.limits.output_bytes)
            .await
            .map_err(|error| match error {
                ProcessError::ResourceLimit => CargoMetadataError::ResourceLimit,
                ProcessError::Unavailable(message) => CargoMetadataError::Internal(message.into()),
            })?;
        if !output.status.success() {
            // A nonzero Cargo exit can mean an unavailable offline cache or
            // tool failure. It is not resolved dependency-policy evidence.
            return Err(CargoMetadataError::Internal(
                "Cargo metadata exited unsuccessfully".into(),
            ));
        }
        let current = read_verified_lock(source_dir, request).map_err(|_| {
            CargoMetadataError::Internal("Cargo.lock changed during metadata".into())
        })?;
        if current != locked {
            return Err(CargoMetadataError::Internal(
                "Cargo.lock changed during metadata".into(),
            ));
        }
        inspect_metadata_document(&output.stdout, source_dir, cargo_home, request, &locked)
    }

    pub fn default_cargo_home(&self) -> &Path {
        &self.cargo_home
    }

    pub fn cargo_path(&self) -> &Path {
        self.cargo.path()
    }
}

fn validate_directory(path: &Path, label: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{label} must be absolute"));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("{label} {} cannot be inspected: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!("{label} must be a directory, not a symlink"));
    }
    Ok(())
}

/// Cargo homes supplied to the offline build stages are dependency caches, not
/// a configuration or credential channel. Registry selection is already bound
/// by the immutable lock graph and scoped materializer receipt.
pub(crate) fn validate_offline_cargo_home(path: &Path) -> Result<(), String> {
    validate_directory(path, "module build Cargo home")?;
    if fs::canonicalize(path).map_err(|_| "module build Cargo home cannot be resolved")? != path {
        return Err("module build Cargo home must retain its canonical path".into());
    }
    for name in ["config", "config.toml", "credentials", "credentials.toml"] {
        match fs::symlink_metadata(path.join(name)) {
            Ok(_) => {
                return Err(format!("module build Cargo home must not contain {name}"));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "module build Cargo home {} cannot inspect {name}: {error}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn inspect_metadata_document(
    output: &[u8],
    source_dir: &Path,
    cargo_home: &Path,
    request: &ModuleBuildRequest,
    locked: &LockedGraph,
) -> Result<(), CargoMetadataError> {
    let document: serde_json::Value = serde_json::from_slice(output)
        .map_err(|_| CargoMetadataError::Internal("Cargo metadata returned invalid JSON".into()))?;
    let packages = document
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .filter(|packages| !packages.is_empty() && packages.len() <= MAX_LOCK_PACKAGES)
        .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
    let workspace_members = document
        .get("workspace_members")
        .and_then(serde_json::Value::as_array)
        .filter(|members| !members.is_empty())
        .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
    let workspace_ids = workspace_members
        .iter()
        .map(|member| member.as_str().map(str::to_owned))
        .collect::<Option<std::collections::BTreeSet<_>>>()
        .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
    let source_dir = fs::canonicalize(source_dir).map_err(|error| {
        CargoMetadataError::Internal(format!(
            "metadata source root cannot be canonicalized: {error}"
        ))
    })?;
    if workspace_ids.len() != workspace_members.len() {
        return Err(CargoMetadataError::DependencyPolicyDenied);
    }
    let mut package_ids = BTreeMap::new();
    let mut observed_packages = BTreeSet::new();
    let mut dependency_count = 0_usize;
    for package in packages {
        let object = package
            .as_object()
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        let id = metadata_text(object, "id")?;
        let name = metadata_text(object, "name")?;
        let version = metadata_text(object, "version")?;
        let source = match object.get("source") {
            Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(source)) => Some(source.clone()),
            _ => return Err(CargoMetadataError::DependencyPolicyDenied),
        };
        let identity = LockedPackageId {
            name: name.to_owned(),
            version: version.to_owned(),
            source,
        };
        if !valid_package_name(name)
            || !locked.packages.contains_key(&identity)
            || !observed_packages.insert(identity.clone())
            || package_ids
                .insert(id.to_owned(), identity.clone())
                .is_some()
        {
            return Err(CargoMetadataError::DependencyPolicyDenied);
        }
        let manifest = fs::canonicalize(metadata_text(object, "manifest_path")?).map_err(|_| {
            CargoMetadataError::Internal("metadata manifest path unavailable".into())
        })?;
        let package_root = manifest
            .parent()
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        if manifest.file_name().and_then(|name| name.to_str()) != Some("Cargo.toml") {
            return Err(CargoMetadataError::DependencyPolicyDenied);
        }
        if let Some(source) = &identity.source {
            inspect_metadata_source(source, request)?;
            if workspace_ids.contains(id)
                || !package_root.starts_with(cargo_home.join("registry/src"))
                || package_root.file_name().and_then(|name| name.to_str())
                    != Some(format!("{name}-{version}").as_str())
            {
                return Err(CargoMetadataError::DependencyPolicyDenied);
            }
        } else if !workspace_ids.contains(id) || !manifest.starts_with(&source_dir) {
            return Err(CargoMetadataError::DependencyPolicyDenied);
        }
        if !request.dependency_policy.allow_native_links
            && object.get("links").is_some_and(|links| !links.is_null())
        {
            return Err(CargoMetadataError::NativeLinkDenied);
        }
        inspect_metadata_targets(object.get("targets"), request, package_root)?;
        let dependencies = object
            .get("dependencies")
            .and_then(serde_json::Value::as_array)
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        dependency_count = dependency_count
            .checked_add(dependencies.len())
            .ok_or(CargoMetadataError::ResourceLimit)?;
        if dependency_count > MAX_LOCK_DEPENDENCIES {
            return Err(CargoMetadataError::ResourceLimit);
        }
        for dependency in dependencies {
            inspect_metadata_dependency(dependency, request)?;
        }
    }
    if workspace_ids.iter().any(|id| !package_ids.contains_key(id)) {
        return Err(CargoMetadataError::DependencyPolicyDenied);
    }
    inspect_metadata_resolve(document.get("resolve"), &package_ids, locked)?;
    Ok(())
}

fn metadata_text<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a str, CargoMetadataError> {
    object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= MAX_LOCK_TEXT_BYTES)
        .ok_or(CargoMetadataError::DependencyPolicyDenied)
}

fn inspect_metadata_source(
    source: &str,
    request: &ModuleBuildRequest,
) -> Result<(), CargoMetadataError> {
    if source.len() > MAX_LOCK_TEXT_BYTES {
        return Err(CargoMetadataError::DependencyPolicyDenied);
    }
    if let Some(registry) = source.strip_prefix("registry+") {
        return if registry_is_allowed(registry, &request.dependency_policy) {
            Ok(())
        } else {
            Err(CargoMetadataError::DependencyPolicyDenied)
        };
    }
    if let Some(git) = source.strip_prefix("git+") {
        return if request.dependency_policy.allow_git_dependencies
            && git_source_has_pinned_revision(git)
        {
            Ok(())
        } else {
            Err(CargoMetadataError::DependencyPolicyDenied)
        };
    }
    Err(CargoMetadataError::DependencyPolicyDenied)
}

fn inspect_metadata_targets(
    targets: Option<&serde_json::Value>,
    request: &ModuleBuildRequest,
    package_root: &Path,
) -> Result<(), CargoMetadataError> {
    let targets = targets
        .and_then(serde_json::Value::as_array)
        .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
    for target in targets {
        let target = target
            .as_object()
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        let source_path = fs::canonicalize(metadata_text(target, "src_path")?)
            .map_err(|_| CargoMetadataError::Internal("metadata target path unavailable".into()))?;
        if !source_path.starts_with(package_root) {
            return Err(CargoMetadataError::DependencyPolicyDenied);
        }
        let kinds = target
            .get("kind")
            .and_then(serde_json::Value::as_array)
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        if !request.dependency_policy.allow_build_scripts
            && kinds
                .iter()
                .any(|kind| kind.as_str() == Some("custom-build"))
        {
            return Err(CargoMetadataError::BuildScriptDenied);
        }
    }
    Ok(())
}

fn inspect_metadata_dependency(
    dependency: &serde_json::Value,
    request: &ModuleBuildRequest,
) -> Result<(), CargoMetadataError> {
    let dependency = dependency
        .as_object()
        .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
    if dependency.get("path").is_some_and(|path| !path.is_null()) {
        return Err(CargoMetadataError::DependencyPolicyDenied);
    }
    if let Some(source) = dependency.get("source").and_then(serde_json::Value::as_str) {
        inspect_metadata_source(source, request)?;
    }
    Ok(())
}

fn inspect_metadata_resolve(
    resolve: Option<&serde_json::Value>,
    package_ids: &BTreeMap<String, LockedPackageId>,
    locked: &LockedGraph,
) -> Result<(), CargoMetadataError> {
    let nodes = resolve
        .and_then(serde_json::Value::as_object)
        .and_then(|resolve| resolve.get("nodes"))
        .and_then(serde_json::Value::as_array)
        .filter(|nodes| !nodes.is_empty() && nodes.len() <= package_ids.len())
        .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
    let mut resolved_ids = BTreeSet::new();
    let mut edges = 0_usize;
    for node in nodes {
        let node = node
            .as_object()
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        let id = metadata_text(node, "id")?;
        let identity = package_ids
            .get(id)
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        if !resolved_ids.insert(id) {
            return Err(CargoMetadataError::DependencyPolicyDenied);
        }
        let expected = &locked
            .packages
            .get(identity)
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?
            .dependencies;
        let dependencies = node
            .get("dependencies")
            .and_then(serde_json::Value::as_array)
            .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
        edges = edges
            .checked_add(dependencies.len())
            .ok_or(CargoMetadataError::ResourceLimit)?;
        if edges > MAX_LOCK_DEPENDENCIES {
            return Err(CargoMetadataError::ResourceLimit);
        }
        let mut seen = BTreeSet::new();
        for edge in dependencies {
            let edge = edge
                .as_str()
                .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
            let target = package_ids
                .get(edge)
                .ok_or(CargoMetadataError::DependencyPolicyDenied)?;
            if !seen.insert(edge) || !expected.contains(target) {
                return Err(CargoMetadataError::DependencyPolicyDenied);
            }
        }
    }
    if resolved_ids.len() != package_ids.len() {
        return Err(CargoMetadataError::DependencyPolicyDenied);
    }
    Ok(())
}

/// Fail-closed Cargo preflight performed before the fixed runner receives a
/// materialized source tree.
///
/// The request lock digest is the SHA-256 digest of the raw `Cargo.lock`
/// bytes. This deliberately binds the exact lock representation, including
/// source URLs and checksums, rather than a lossy reserialization. The fixed
/// runner must still perform its own locked graph inspection before executing
/// Cargo commands; this preflight prevents obvious policy bypasses at the
/// worker boundary.
pub struct SourcePolicyPreflight;

impl SourcePolicyPreflight {
    pub async fn inspect(
        source_dir: &Path,
        request: &ModuleBuildRequest,
    ) -> Result<(), SourcePolicyError> {
        let source_dir = source_dir.to_path_buf();
        let policy = request.dependency_policy.clone();
        let disk_limit = request.limits.disk_bytes;
        tokio::task::spawn_blocking(move || inspect_source(&source_dir, &policy, disk_limit))
            .await
            .map_err(|error| {
                SourcePolicyError::Internal(format!("policy preflight failed: {error}"))
            })?
    }
}

fn inspect_source(
    source_dir: &Path,
    policy: &ModuleBuildDependencyPolicy,
    disk_limit: u64,
) -> Result<(), SourcePolicyError> {
    read_verified_lock_with_policy(source_dir, policy, disk_limit)?;
    reject_cargo_config(source_dir)?;
    let manifests = find_manifests(source_dir)?;
    if manifests.is_empty() {
        return Err(SourcePolicyError::DependencyPolicyDenied);
    }
    for manifest_path in manifests {
        inspect_manifest(&manifest_path, policy)?;
    }
    Ok(())
}

pub(crate) fn read_verified_lock(
    source_dir: &Path,
    request: &ModuleBuildRequest,
) -> Result<LockedGraph, SourcePolicyError> {
    read_verified_lock_with_policy(
        source_dir,
        &request.dependency_policy,
        request.limits.disk_bytes,
    )
}

fn read_verified_lock_with_policy(
    source_dir: &Path,
    policy: &ModuleBuildDependencyPolicy,
    disk_limit: u64,
) -> Result<LockedGraph, SourcePolicyError> {
    let lock_bytes = read_bounded(
        &source_dir.join("Cargo.lock"),
        disk_limit.min(MAX_LOCK_BYTES),
    )?;
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&lock_bytes)));
    if digest != policy.lock_digest {
        return Err(SourcePolicyError::DependencyPolicyDenied);
    }
    let lock = toml::from_str(
        std::str::from_utf8(&lock_bytes).map_err(|_| SourcePolicyError::DependencyPolicyDenied)?,
    )
    .map_err(|_| SourcePolicyError::DependencyPolicyDenied)?;
    inspect_resolved_lock_graph(&lock, policy)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, SourcePolicyError> {
    let parent = path
        .parent()
        .ok_or(SourcePolicyError::DependencyPolicyDenied)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(SourcePolicyError::DependencyPolicyDenied)?;
    let directory = crate::OutputDirectory::open(parent).map_err(policy_file_error)?;
    directory.read(name, limit).map_err(policy_file_error)
}

fn policy_file_error(error: crate::OutputError) -> SourcePolicyError {
    match error {
        crate::OutputError::Invalid
        | crate::OutputError::ResourceLimit
        | crate::OutputError::Unavailable(std::io::ErrorKind::NotFound) => {
            SourcePolicyError::DependencyPolicyDenied
        }
        error => SourcePolicyError::Internal(error.to_string()),
    }
}

pub(crate) fn reject_cargo_config(source_dir: &Path) -> Result<(), SourcePolicyError> {
    // Cargo discovers project configuration from the current directory through
    // every ancestor. Checking only the extracted source root would leave a
    // deployment-owned workdir configuration able to alter the fixed offline
    // command or its registry behavior.
    for directory in source_dir.ancestors() {
        let cargo_dir = directory.join(".cargo");
        for name in ["config", "config.toml"] {
            let path = cargo_dir.join(name);
            match fs::symlink_metadata(&path) {
                Ok(_) => return Err(SourcePolicyError::DependencyPolicyDenied),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(SourcePolicyError::Internal(format!(
                        "{} cannot be inspected: {error}",
                        path.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

fn find_manifests(source_dir: &Path) -> Result<Vec<PathBuf>, SourcePolicyError> {
    let mut pending = vec![source_dir.to_path_buf()];
    let mut manifests = Vec::new();
    let mut observed_entries = 0_u32;
    while let Some(directory) = pending.pop() {
        let entries = fs::read_dir(&directory).map_err(|error| {
            SourcePolicyError::Internal(format!(
                "{} cannot be listed: {error}",
                directory.display()
            ))
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| SourcePolicyError::Internal(error.to_string()))?;
            observed_entries = observed_entries
                .checked_add(1)
                .ok_or(SourcePolicyError::DependencyPolicyDenied)?;
            if observed_entries > crate::source::MAX_SOURCE_ARCHIVE_ENTRIES {
                return Err(SourcePolicyError::DependencyPolicyDenied);
            }
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                SourcePolicyError::Internal(format!(
                    "{} cannot be inspected: {error}",
                    path.display()
                ))
            })?;
            if metadata.file_type().is_symlink() {
                return Err(SourcePolicyError::DependencyPolicyDenied);
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if !metadata.is_file() {
                return Err(SourcePolicyError::DependencyPolicyDenied);
            } else if entry.file_name() == "Cargo.toml" {
                if metadata.len() > MAX_MANIFEST_BYTES || manifests.len() == MAX_MANIFEST_COUNT {
                    return Err(SourcePolicyError::DependencyPolicyDenied);
                }
                manifests.push(path);
            }
        }
    }
    Ok(manifests)
}

fn inspect_manifest(
    manifest_path: &Path,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<(), SourcePolicyError> {
    let contents = read_bounded(manifest_path, MAX_MANIFEST_BYTES)?;
    let manifest: toml::Value = toml::from_str(
        std::str::from_utf8(&contents).map_err(|_| SourcePolicyError::DependencyPolicyDenied)?,
    )
    .map_err(|_| SourcePolicyError::DependencyPolicyDenied)?;
    let table = manifest
        .as_table()
        .ok_or(SourcePolicyError::DependencyPolicyDenied)?;
    if let Some(package) = table.get("package").and_then(toml::Value::as_table) {
        let build_is_disabled = matches!(package.get("build"), Some(toml::Value::Boolean(false)));
        if !policy.allow_build_scripts
            && (!build_is_disabled
                && (package.contains_key("build")
                    || manifest_path.with_file_name("build.rs").exists()))
        {
            return Err(SourcePolicyError::BuildScriptDenied);
        }
        if !policy.allow_native_links && package.contains_key("links") {
            return Err(SourcePolicyError::NativeLinkDenied);
        }
    }
    inspect_manifest_table(table, policy)
}

/// Check a checksum-authenticated dependency manifest before the host Cargo
/// process can follow any declared path dependency. The normalized published
/// crate must identify the exact package in Cargo.lock.
pub(crate) fn inspect_cached_manifest(
    contents: &[u8],
    expected_name: &str,
    expected_version: &str,
    has_build_script: bool,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<toml::Value, SourcePolicyError> {
    let denied = || SourcePolicyError::DependencyPolicyDenied;
    if contents.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(denied());
    }
    let manifest: toml::Value =
        toml::from_str(std::str::from_utf8(contents).map_err(|_| denied())?)
            .map_err(|_| denied())?;
    let table = manifest.as_table().ok_or_else(denied)?;
    let package = table
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or_else(denied)?;
    if package.get("name").and_then(toml::Value::as_str) != Some(expected_name)
        || package.get("version").and_then(toml::Value::as_str) != Some(expected_version)
    {
        return Err(denied());
    }
    let build_disabled = matches!(package.get("build"), Some(toml::Value::Boolean(false)));
    if !policy.allow_build_scripts
        && !build_disabled
        && (package.contains_key("build") || has_build_script)
    {
        return Err(SourcePolicyError::BuildScriptDenied);
    }
    if !policy.allow_native_links && package.contains_key("links") {
        return Err(SourcePolicyError::NativeLinkDenied);
    }
    inspect_manifest_table(table, policy)?;
    Ok(manifest)
}

fn inspect_manifest_table(
    table: &toml::map::Map<String, toml::Value>,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<(), SourcePolicyError> {
    for (key, value) in table {
        match key.as_str() {
            "patch" | "replace" => return Err(SourcePolicyError::DependencyPolicyDenied),
            "dependencies" | "dev-dependencies" | "build-dependencies" | "dev_dependencies"
            | "build_dependencies" => {
                inspect_dependency_value(value, policy)?;
            }
            _ => inspect_manifest_value(value, policy)?,
        }
    }
    Ok(())
}

fn inspect_manifest_value(
    value: &toml::Value,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<(), SourcePolicyError> {
    match value {
        toml::Value::Table(table) => inspect_manifest_table(table, policy),
        toml::Value::Array(values) => {
            for value in values {
                inspect_manifest_value(value, policy)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn inspect_dependency_value(
    value: &toml::Value,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<(), SourcePolicyError> {
    match value {
        toml::Value::Table(table) => {
            for (key, value) in table {
                match key.as_str() {
                    "git" if !policy.allow_git_dependencies => {
                        return Err(SourcePolicyError::DependencyPolicyDenied);
                    }
                    "path" => return Err(SourcePolicyError::DependencyPolicyDenied),
                    "registry" | "registry-index" | "registry_index" => {
                        let registry = value
                            .as_str()
                            .ok_or(SourcePolicyError::DependencyPolicyDenied)?;
                        let crates_io_alias = ((key == "registry" && registry == "crates-io")
                            || (key != "registry"
                                && registry == "sparse+https://index.crates.io/"))
                            && policy
                                .allowed_registries
                                .iter()
                                .any(|allowed| allowed == "https://crates.io");
                        if !crates_io_alias && !registry_is_allowed(registry, policy) {
                            return Err(SourcePolicyError::DependencyPolicyDenied);
                        }
                    }
                    _ => inspect_dependency_value(value, policy)?,
                }
            }
            Ok(())
        }
        toml::Value::Array(values) => {
            for value in values {
                inspect_dependency_value(value, policy)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Inspect the graph Cargo has already resolved and persisted. Running
/// `cargo metadata` remains a later, runner-owned step after controlled
/// dependency materialization; this parser performs no network or code
/// execution before the worker accepts immutable source.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LockedPackageId {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LockedPackage {
    pub(crate) checksum: Option<String>,
    dependencies: BTreeSet<LockedPackageId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LockedGraph {
    pub(crate) packages: BTreeMap<LockedPackageId, LockedPackage>,
}

fn inspect_resolved_lock_graph(
    lock: &toml::Value,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<LockedGraph, SourcePolicyError> {
    let denied = || SourcePolicyError::DependencyPolicyDenied;
    let packages = lock
        .get("package")
        .and_then(toml::Value::as_array)
        .filter(|packages| !packages.is_empty() && packages.len() <= MAX_LOCK_PACKAGES)
        .ok_or_else(denied)?;
    let mut graph = LockedGraph {
        packages: BTreeMap::new(),
    };
    let mut by_name: BTreeMap<String, Option<LockedPackageId>> = BTreeMap::new();
    let mut by_version: BTreeMap<(String, String), Option<LockedPackageId>> = BTreeMap::new();
    let mut pending = Vec::with_capacity(packages.len());
    let mut total_dependencies = 0_usize;
    for package in packages {
        let table = package.as_table().ok_or_else(denied)?;
        let name = lock_text(table, "name")?;
        let version = lock_text(table, "version")?;
        if !valid_package_name(name) || semver::Version::parse(version).is_err() {
            return Err(denied());
        }
        let source = table
            .get("source")
            .map(|_| lock_text(table, "source"))
            .transpose()?;
        if let Some(source) = source {
            inspect_locked_source(source, table.get("checksum"), policy)?;
        } else if table.contains_key("checksum") {
            return Err(denied());
        }
        let identity = LockedPackageId {
            name: name.to_owned(),
            version: version.to_owned(),
            source: source.map(str::to_owned),
        };
        let checksum = table
            .get("checksum")
            .and_then(toml::Value::as_str)
            .map(str::to_ascii_lowercase);
        if graph
            .packages
            .insert(
                identity.clone(),
                LockedPackage {
                    checksum,
                    dependencies: BTreeSet::new(),
                },
            )
            .is_some()
        {
            return Err(denied());
        }
        by_name
            .entry(identity.name.clone())
            .and_modify(|value| *value = None)
            .or_insert(Some(identity.clone()));
        by_version
            .entry((identity.name.clone(), identity.version.clone()))
            .and_modify(|value| *value = None)
            .or_insert(Some(identity.clone()));
        let dependencies = table
            .get("dependencies")
            .map(|value| value.as_array().ok_or_else(denied))
            .transpose()?;
        let count = dependencies.map_or(0, Vec::len);
        total_dependencies = total_dependencies.checked_add(count).ok_or_else(denied)?;
        if total_dependencies > MAX_LOCK_DEPENDENCIES {
            return Err(denied());
        }
        pending.push((identity, dependencies));
    }
    for (identity, dependencies) in pending {
        let Some(dependencies) = dependencies else {
            continue;
        };
        let mut resolved = BTreeSet::new();
        for dependency in dependencies {
            let dependency = dependency
                .as_str()
                .filter(|value| value.len() <= MAX_LOCK_TEXT_BYTES * 3)
                .ok_or_else(denied)?;
            let mut parts = dependency.split_ascii_whitespace();
            let name = parts
                .next()
                .filter(|value| valid_package_name(value))
                .ok_or_else(denied)?;
            let version = parts.next();
            let source = parts.next();
            if parts.next().is_some() {
                return Err(denied());
            }
            let target = match (version, source) {
                (None, None) => by_name.get(name).and_then(Option::as_ref).cloned(),
                (Some(version), None) => by_version
                    .get(&(name.to_owned(), version.to_owned()))
                    .and_then(Option::as_ref)
                    .cloned(),
                (Some(version), Some(source)) => {
                    let source = source
                        .strip_prefix('(')
                        .and_then(|source| source.strip_suffix(')'))
                        .ok_or_else(denied)?;
                    let target = LockedPackageId {
                        name: name.to_owned(),
                        version: version.to_owned(),
                        source: Some(source.to_owned()),
                    };
                    graph.packages.contains_key(&target).then_some(target)
                }
                (None, Some(_)) => None,
            }
            .ok_or_else(denied)?;
            if !resolved.insert(target) {
                return Err(denied());
            }
        }
        graph
            .packages
            .get_mut(&identity)
            .ok_or_else(denied)?
            .dependencies = resolved;
    }
    Ok(graph)
}

fn lock_text<'a>(
    table: &'a toml::map::Map<String, toml::Value>,
    key: &str,
) -> Result<&'a str, SourcePolicyError> {
    let value = table
        .get(key)
        .and_then(toml::Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= MAX_LOCK_TEXT_BYTES)
        .ok_or(SourcePolicyError::DependencyPolicyDenied)?;
    Ok(value)
}

fn inspect_locked_source(
    source: &str,
    checksum: Option<&toml::Value>,
    policy: &ModuleBuildDependencyPolicy,
) -> Result<(), SourcePolicyError> {
    if let Some(registry) = source.strip_prefix("registry+") {
        if !registry_is_allowed(registry, policy) || !valid_registry_checksum(checksum) {
            return Err(SourcePolicyError::DependencyPolicyDenied);
        }
        return Ok(());
    }
    if let Some(git) = source.strip_prefix("git+") {
        if !policy.allow_git_dependencies
            || checksum.is_some()
            || !git_source_has_pinned_revision(git)
        {
            return Err(SourcePolicyError::DependencyPolicyDenied);
        }
        return Ok(());
    }
    Err(SourcePolicyError::DependencyPolicyDenied)
}

fn valid_registry_checksum(checksum: Option<&toml::Value>) -> bool {
    checksum
        .and_then(toml::Value::as_str)
        .is_some_and(|checksum| {
            checksum.len() == 64
                && checksum
                    .chars()
                    .all(|character| character.is_ascii_hexdigit())
        })
}

fn git_source_has_pinned_revision(source: &str) -> bool {
    let Some((repository, revision)) = source.rsplit_once('#') else {
        return false;
    };
    !repository.is_empty()
        && !url_has_credentials(repository)
        && (40..=128).contains(&revision.len())
        && revision
            .chars()
            .all(|character| character.is_ascii_hexdigit())
}

fn valid_package_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

fn registry_is_allowed(registry: &str, policy: &ModuleBuildDependencyPolicy) -> bool {
    !url_has_credentials(registry)
        && policy.allowed_registries.iter().any(|allowed| {
            !url_has_credentials(allowed)
                && (allowed == registry
                    || (allowed == "https://crates.io"
                        && registry == "https://github.com/rust-lang/crates.io-index"))
        })
}

fn url_has_credentials(value: &str) -> bool {
    value
        .split_once("://")
        .is_some_and(|(_, authority_and_path)| {
            authority_and_path
                .split('/')
                .next()
                .is_some_and(|authority| authority.contains('@'))
        })
}

#[cfg(test)]
mod tests {
    use super::{SourcePolicyError, inspect_resolved_lock_graph};
    use rustok_modules::ModuleBuildDependencyPolicy;

    fn policy() -> ModuleBuildDependencyPolicy {
        ModuleBuildDependencyPolicy {
            lock_digest: format!("sha256:{}", "a".repeat(64)),
            allowed_registries: vec!["https://crates.io".to_string()],
            allow_git_dependencies: false,
            allow_build_scripts: false,
            allow_native_links: false,
        }
    }

    fn lock(source: &str) -> toml::Value {
        toml::from_str(source).expect("Cargo.lock fixture")
    }

    fn package_mut(lock: &mut toml::Value, index: usize) -> &mut toml::Value {
        lock.get_mut("package")
            .and_then(toml::Value::as_array_mut)
            .and_then(|packages| packages.get_mut(index))
            .expect("package fixture")
    }

    #[test]
    fn resolved_lock_fixture_accepts_only_allowlisted_checksummed_registry_graph() {
        let valid = lock(&format!(
            r#"
[[package]]
name = "module"
version = "1.0.0"
dependencies = ["dependency 1.2.3"]

[[package]]
name = "dependency"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{}"
"#,
            "b".repeat(64)
        ));

        assert!(inspect_resolved_lock_graph(&valid, &policy()).is_ok());

        let mut missing_checksum = valid.clone();
        package_mut(&mut missing_checksum, 1)
            .as_table_mut()
            .expect("dependency package")
            .remove("checksum");
        assert!(matches!(
            inspect_resolved_lock_graph(&missing_checksum, &policy()),
            Err(SourcePolicyError::DependencyPolicyDenied)
        ));

        let mut credential_source = valid.clone();
        package_mut(&mut credential_source, 1)
            .as_table_mut()
            .expect("dependency package")
            .insert(
                "source".to_string(),
                toml::Value::String("registry+https://token@crates.io/index".to_string()),
            );
        assert!(matches!(
            inspect_resolved_lock_graph(&credential_source, &policy()),
            Err(SourcePolicyError::DependencyPolicyDenied)
        ));
    }

    #[test]
    fn resolved_lock_fixture_rejects_unpinned_git_and_dangling_dependencies() {
        let git = lock(
            r#"
[[package]]
name = "module"
version = "1.0.0"

[[package]]
name = "dependency"
version = "1.2.3"
source = "git+https://github.com/example/dependency"
"#,
        );
        let mut git_policy = policy();
        git_policy.allow_git_dependencies = true;
        assert!(matches!(
            inspect_resolved_lock_graph(&git, &git_policy),
            Err(SourcePolicyError::DependencyPolicyDenied)
        ));

        let dangling = lock(
            r#"
[[package]]
name = "module"
version = "1.0.0"
dependencies = ["missing 9.9.9"]
"#,
        );
        assert!(matches!(
            inspect_resolved_lock_graph(&dangling, &policy()),
            Err(SourcePolicyError::DependencyPolicyDenied)
        ));
    }

    #[test]
    fn lock_and_resolve_reject_wrong_version_and_ambiguous_edges() {
        let valid = lock(&format!(
            r#"
[[package]]
name = "module"
version = "1.0.0"
dependencies = ["dependency 1.2.3"]
[[package]]
name = "dependency"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{}"
[[package]]
name = "dependency"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{}"
"#,
            "b".repeat(64),
            "c".repeat(64)
        ));
        let graph = inspect_resolved_lock_graph(&valid, &policy()).unwrap();
        let mut wrong = valid.clone();
        package_mut(&mut wrong, 0).as_table_mut().unwrap().insert(
            "dependencies".into(),
            toml::Value::Array(vec![toml::Value::String("dependency".into())]),
        );
        assert!(inspect_resolved_lock_graph(&wrong, &policy()).is_err());
        let mut wrong_version = valid.clone();
        package_mut(&mut wrong_version, 0)
            .as_table_mut()
            .unwrap()
            .insert(
                "dependencies".into(),
                toml::Value::Array(vec![toml::Value::String("dependency 9.9.9".into())]),
            );
        assert!(inspect_resolved_lock_graph(&wrong_version, &policy()).is_err());
        let mut package_ids = std::collections::BTreeMap::new();
        for id in graph.packages.keys() {
            package_ids.insert(format!("{}-{}", id.name, id.version), id.clone());
        }
        let accepted = serde_json::json!({"nodes":[
            {"id":"module-1.0.0","dependencies":["dependency-1.2.3"]},
            {"id":"dependency-1.2.3","dependencies":[]},
            {"id":"dependency-2.0.0","dependencies":[]}
        ]});
        assert!(super::inspect_metadata_resolve(Some(&accepted), &package_ids, &graph).is_ok());
        let mut substituted = accepted;
        substituted["nodes"][0]["dependencies"] = serde_json::json!(["dependency-2.0.0"]);
        assert!(super::inspect_metadata_resolve(Some(&substituted), &package_ids, &graph).is_err());
    }

    #[test]
    fn resolved_lock_fixture_accepts_allowlisted_git_only_with_exact_revision() {
        let revision = "c".repeat(40);
        let git = lock(&format!(
            r#"
[[package]]
name = "dependency"
version = "1.2.3"
source = "git+https://github.com/example/dependency#{revision}"
"#
        ));
        let mut git_policy = policy();
        git_policy.allow_git_dependencies = true;

        assert!(inspect_resolved_lock_graph(&git, &git_policy).is_ok());
    }
}
