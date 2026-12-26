//! Import lock-checksummed archives and derive sparse-index records into a
//! fresh Cargo home. Neither a prewarmed cache nor a materializer's unpacked
//! registry/git sources are execution authority.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use rustok_build_source::{SourceTreeEntry, SourceTreeManifest};
use rustok_modules::ModuleBuildDependencyPolicy;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::{
    OutputDirectory, OutputError,
    output::{FileVersion, verify_exact_tree},
    policy::LockedGraph,
    sparse_index::{IndexRecord, SparseCacheBuilder},
};

const CRATES_IO_LOCK_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";
const SPARSE_INDEX_PREFIX: &str = "index.crates.io-";
const INDEX_CONFIG: &[u8] =
    br#"{"dl":"https://static.crates.io/crates","api":"https://crates.io"}"#;
const MAX_DIRECTORY_ENTRIES: usize = 65_536;
const MAX_PACKAGE_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PACKAGE_ENTRIES: usize = 32_768;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CacheError {
    #[error("offline Cargo cache evidence unavailable or inconsistent")]
    Unverified,
    #[error("offline Cargo cache resource limit exceeded")]
    ResourceLimit,
    #[error("locked dependency manifest violates dependency policy")]
    DependencyPolicyDenied,
    #[error("locked dependency build script denied")]
    BuildScriptDenied,
    #[error("locked dependency native link denied")]
    NativeLinkDenied,
}

impl From<OutputError> for CacheError {
    fn from(error: OutputError) -> Self {
        match error {
            OutputError::ResourceLimit => Self::ResourceLimit,
            _ => Self::Unverified,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CacheFile {
    bytes: u64,
    digest: String,
}

/// The complete list of files that may be admitted into a fresh build home.
/// Sorted keys are portable, slash-separated relative paths.
#[derive(Debug)]
pub(crate) struct CacheSnapshot {
    lock_digest: String,
    files: BTreeMap<String, CacheFile>,
    bytes: u64,
    expanded_bytes: u64,
}

/// Retain the exact checked seed directory across launcher execution. The
/// launcher must create its writable Cargo home separately. Hashes and local
/// inode/version observations are checked again before accepting any result.
#[derive(Debug)]
pub(crate) struct CacheSeed {
    path: PathBuf,
    directory: OutputDirectory,
    versions: BTreeMap<PathBuf, FileVersion>,
}

impl CacheSnapshot {
    fn new(lock_digest: &str) -> Self {
        Self {
            lock_digest: lock_digest.to_owned(),
            files: BTreeMap::new(),
            bytes: 0,
            expanded_bytes: 0,
        }
    }

    fn insert(&mut self, path: String, file: CacheFile, limit: u64) -> Result<(), CacheError> {
        let bytes = self
            .bytes
            .checked_add(file.bytes)
            .ok_or(CacheError::ResourceLimit)?;
        if bytes
            .checked_add(self.expanded_bytes)
            .is_none_or(|total| total > limit)
        {
            return Err(CacheError::ResourceLimit);
        }
        if self.files.insert(path, file).is_some() {
            return Err(CacheError::Unverified);
        }
        self.bytes = bytes;
        Ok(())
    }

    fn remaining(&self, budget: u64) -> u64 {
        budget.saturating_sub(self.bytes.saturating_add(self.expanded_bytes))
    }

    /// Canonical digest of the exact initial files, not Cargo's later mutable
    /// scratch state. The external launcher independently verifies it before
    /// allowing Cargo to unpack/use the cache.
    pub(crate) fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(b"rustok.module.build.offline-cache.v1\0");
        hash.update(self.lock_digest.as_bytes());
        hash.update([0]);
        for (path, file) in &self.files {
            hash.update((path.len() as u64).to_be_bytes());
            hash.update(path.as_bytes());
            hash.update(file.bytes.to_be_bytes());
            hash.update(file.digest.as_bytes());
        }
        format!("sha256:{}", hex::encode(hash.finalize()))
    }

    /// Create a cold, immutable input seed from the imported metadata cache.
    /// Reserve both the seed and the launcher's separate writable home.
    /// Metadata's unpacked sources and mutable state are never copied.
    pub(crate) fn stage_cache_seed(
        &self,
        metadata_home: &Path,
        seed_dir: &Path,
        budget: u64,
        deadline: Instant,
    ) -> Result<CacheSeed, CacheError> {
        if self
            .bytes
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(self.expanded_bytes))
            .is_none_or(|total| total > budget)
        {
            return Err(CacheError::ResourceLimit);
        }
        let source = OutputDirectory::open(metadata_home)?;
        create_home(seed_dir)?;
        let mut copied = 0_u64;
        for (path, expected) in &self.files {
            let actual = copy_file(&source, seed_dir, path, expected.bytes, deadline)
                .map_err(|_| CacheError::Unverified)?;
            if &actual != expected {
                return Err(CacheError::Unverified);
            }
            copied = copied
                .checked_add(actual.bytes)
                .ok_or(CacheError::ResourceLimit)?;
        }
        if copied != self.bytes {
            return Err(CacheError::Unverified);
        }
        // Verify that the exact initial tree still has no extra files/dirs
        // and that every byte matches the imported manifest.
        let directory = OutputDirectory::open(seed_dir)?;
        let versions = self
            .verify_home(&directory, deadline)
            .map_err(|_| CacheError::Unverified)?;
        directory.ensure_current_path(seed_dir)?;
        Ok(CacheSeed {
            path: seed_dir.to_path_buf(),
            directory,
            versions,
        })
    }

    pub(crate) fn verify_seed(
        &self,
        seed: &CacheSeed,
        deadline: Instant,
    ) -> Result<(), CacheError> {
        seed.directory.ensure_current_path(&seed.path)?;
        let observed = self.verify_home(&seed.directory, deadline)?;
        seed.directory.ensure_current_path(&seed.path)?;
        if observed != seed.versions {
            return Err(CacheError::Unverified);
        }
        Ok(())
    }

    fn verify_home(
        &self,
        home: &OutputDirectory,
        deadline: Instant,
    ) -> Result<BTreeMap<PathBuf, FileVersion>, CacheError> {
        let mut tree = SourceTreeManifest::new();
        let mut bytes = 0_u64;
        for (relative, file) in &self.files {
            if Instant::now() >= deadline {
                return Err(CacheError::ResourceLimit);
            }
            let path = PathBuf::from(relative);
            if file.bytes == 0
                || tree
                    .insert(
                        path.clone(),
                        SourceTreeEntry::File {
                            bytes: file.bytes,
                            digest: file.digest.clone(),
                        },
                    )
                    .is_some()
            {
                return Err(CacheError::Unverified);
            }
            bytes = bytes
                .checked_add(file.bytes)
                .ok_or(CacheError::ResourceLimit)?;
            for parent in path
                .ancestors()
                .skip(1)
                .filter(|part| !part.as_os_str().is_empty())
            {
                if *tree
                    .entry(parent.to_path_buf())
                    .or_insert(SourceTreeEntry::Directory)
                    != SourceTreeEntry::Directory
                {
                    return Err(CacheError::Unverified);
                }
            }
        }
        if bytes != self.bytes {
            return Err(CacheError::Unverified);
        }
        Ok(verify_exact_tree(
            home,
            &tree,
            MAX_DIRECTORY_ENTRIES,
            deadline,
        )?)
    }
}

/// Import only the current supported crates.io sparse registry format.
/// Other sources, including Git checkouts, cannot be attributed to a
/// checksum-verified registry archive and fail closed. The public authoring
/// owner already selects only crates.io with Git disabled.
pub(crate) fn stage_metadata_home(
    provider_home: &Path,
    metadata_home: &Path,
    lock_digest: &str,
    locked: &LockedGraph,
    policy: &ModuleBuildDependencyPolicy,
    budget: u64,
    deadline: Instant,
) -> Result<CacheSnapshot, CacheError> {
    // Bound metadata and the eventual writable build home, including unpacking.
    // Below we also reserve a third compressed copy for the immutable seed.
    let total_budget = budget;
    let budget = budget / 2;
    let mut snapshot = CacheSnapshot::new(lock_digest);
    let mut packages = BTreeMap::<String, Vec<_>>::new();
    for (package, evidence) in &locked.packages {
        let Some(source) = &package.source else {
            continue;
        };
        if source != CRATES_IO_LOCK_SOURCE {
            return Err(CacheError::Unverified);
        }
        let checksum = evidence.checksum.as_ref().ok_or(CacheError::Unverified)?;
        packages
            .entry(package.name.to_ascii_lowercase())
            .or_default()
            .push((package, checksum));
    }
    crate::policy::validate_offline_cargo_home(provider_home)
        .map_err(|_| CacheError::Unverified)?;
    create_home(metadata_home)?;
    if packages.is_empty() {
        return Ok(snapshot);
    }
    let provider = OutputDirectory::open(provider_home)?;
    let cache = provider.child("registry")?.child("cache")?;
    let candidates = cache
        .names(MAX_DIRECTORY_ENTRIES)?
        .into_iter()
        .filter(|name| {
            name.strip_prefix(SPARSE_INDEX_PREFIX)
                .is_some_and(|suffix| {
                    suffix.len() == 16
                        && suffix
                            .bytes()
                            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                })
        })
        .collect::<Vec<_>>();
    let [index_dir] = candidates.as_slice() else {
        return Err(CacheError::Unverified);
    };
    // Only compressed archive layout is used from the provider. Its sparse
    // index files can be absent, corrupt or adversarial; none are imported.
    cache.child(index_dir)?;
    for (name, versions) in packages {
        let mut derived = SparseCacheBuilder::new();
        for (package, checksum) in versions {
            let archive = format!("{}-{}.crate", package.name, package.version);
            let path = format!("registry/cache/{index_dir}/{archive}");
            let file = copy_file(
                &provider,
                metadata_home,
                &path,
                snapshot.remaining(budget),
                deadline,
            )?;
            if file.digest != format!("sha256:{checksum}") {
                return Err(CacheError::Unverified);
            }
            snapshot.insert(path.clone(), file, budget)?;
            let (expanded, manifest) = inspect_crate(
                metadata_home,
                &path,
                package,
                policy,
                snapshot.remaining(budget).min(MAX_PACKAGE_EXPANDED_BYTES),
                deadline,
            )?;
            snapshot.expanded_bytes = snapshot
                .expanded_bytes
                .checked_add(expanded)
                .ok_or(CacheError::ResourceLimit)?;
            derived.push(&IndexRecord::from_manifest(&manifest, package, checksum)?)?;
        }
        let bytes = derived.finish()?;
        if Instant::now() >= deadline || bytes.len() as u64 > snapshot.remaining(budget) {
            return Err(CacheError::ResourceLimit);
        }
        let path = format!(
            "registry/index/{index_dir}/.cache/{}",
            sparse_index_path(&name)
        );
        let mut file = create_file(metadata_home, &path)?;
        file.write_all(&bytes).map_err(|_| CacheError::Unverified)?;
        file.sync_all().map_err(|_| CacheError::Unverified)?;
        snapshot.insert(
            path,
            CacheFile {
                bytes: bytes.len() as u64,
                digest: format!("sha256:{}", hex::encode(Sha256::digest(&bytes))),
            },
            budget,
        )?;
    }
    // No provider-selected HTTP endpoint or config is carried into Cargo.
    let path = format!("registry/index/{index_dir}/config.json");
    if Instant::now() >= deadline || INDEX_CONFIG.len() as u64 > snapshot.remaining(budget) {
        return Err(CacheError::ResourceLimit);
    }
    let mut config = create_file(metadata_home, &path)?;
    config
        .write_all(INDEX_CONFIG)
        .map_err(|_| CacheError::Unverified)?;
    config.sync_all().map_err(|_| CacheError::Unverified)?;
    snapshot.insert(
        path,
        CacheFile {
            bytes: INDEX_CONFIG.len() as u64,
            digest: format!("sha256:{}", hex::encode(Sha256::digest(INDEX_CONFIG))),
        },
        budget,
    )?;
    // Three cold copies, two potentially expanded homes.
    if snapshot
        .bytes
        .checked_mul(3)
        .and_then(|bytes| {
            snapshot
                .expanded_bytes
                .checked_mul(2)
                .and_then(|expanded| bytes.checked_add(expanded))
        })
        .is_none_or(|required| required > total_budget)
    {
        return Err(CacheError::ResourceLimit);
    }
    Ok(snapshot)
}

fn sparse_index_path(name: &str) -> String {
    // Lock names have been validated as nonempty ASCII crate names.
    match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

fn create_home(path: &Path) -> Result<(), CacheError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|_| CacheError::Unverified)
}

fn create_file(root: &Path, relative: &str) -> Result<File, CacheError> {
    let path = root.join(relative);
    let parent = path.parent().ok_or(CacheError::Unverified)?;
    fs::create_dir_all(parent).map_err(|_| CacheError::Unverified)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| CacheError::Unverified)
}

fn copy_file(
    root: &OutputDirectory,
    destination: &Path,
    relative: &str,
    maximum: u64,
    deadline: Instant,
) -> Result<CacheFile, CacheError> {
    let parts = relative.split('/').collect::<Vec<_>>();
    let (name, parents) = parts.split_last().ok_or(CacheError::Unverified)?;
    let mut directory = root.clone();
    for part in parents {
        directory = directory.child(part)?;
    }
    let mut target = create_file(destination, relative)?;
    let (bytes, digest) = directory.stream_to(name, &mut target, maximum, deadline)?;
    target.sync_all().map_err(|_| CacheError::Unverified)?;
    Ok(CacheFile { bytes, digest })
}

/// Cargo metadata can unpack crate archives on the host. Bound expansion
/// before allowing Cargo to see them, and reject links/special entries and
/// noncanonical paths. No archive is extracted by this inspection routine.
fn inspect_crate(
    home: &Path,
    relative: &str,
    package: &crate::policy::LockedPackageId,
    policy: &ModuleBuildDependencyPolicy,
    limit: u64,
    deadline: Instant,
) -> Result<(u64, toml::Value), CacheError> {
    let package_root = format!("{}-{}", package.name, package.version);
    let manifest_path = format!("{package_root}/Cargo.toml");
    let build_script_path = format!("{package_root}/build.rs");
    let parts = relative.split('/').collect::<Vec<_>>();
    let (name, parents) = parts.split_last().ok_or(CacheError::Unverified)?;
    let mut dir = OutputDirectory::open(home)?;
    for part in parents {
        dir = dir.child(part)?;
    }
    let file = dir.open_checked(name)?;
    let decoded = flate2::read::MultiGzDecoder::new(file);
    let mut bounded = BoundedExpansion {
        decoded,
        limit,
        bytes: 0,
        exceeded: false,
        deadline,
    };
    let parsed = (|| -> Result<toml::Value, CacheError> {
        let mut archive = tar::Archive::new(&mut bounded);
        let mut nodes = BTreeMap::<String, bool>::new();
        let mut explicit = BTreeSet::new();
        let mut manifest = None;
        let mut has_build_script = false;
        for entry in archive.entries().map_err(|_| CacheError::Unverified)? {
            let mut entry = entry.map_err(|_| CacheError::Unverified)?;
            let kind = entry.header().entry_type().as_byte();
            let is_directory = kind == b'5';
            if !is_directory && !matches!(kind, 0 | b'0') {
                return Err(CacheError::Unverified);
            }
            let size = entry.size();
            if size > limit || (is_directory && size != 0) {
                return Err(CacheError::ResourceLimit);
            }
            let path_bytes = entry.path_bytes();
            let path = std::str::from_utf8(&path_bytes).map_err(|_| CacheError::Unverified)?;
            let path = if is_directory {
                path.strip_suffix('/').unwrap_or(path)
            } else {
                path
            };
            if path.len() > 2048
                || path.contains(['\\', ':'])
                || path.chars().any(char::is_control)
                || path
                    .split('/')
                    .any(|part| part.is_empty() || matches!(part, "." | ".."))
                || path.split('/').next() != Some(package_root.as_str())
                || (!is_directory && path == package_root)
                || !explicit.insert(path.to_owned())
            {
                return Err(CacheError::Unverified);
            }
            for ancestor in Path::new(path)
                .ancestors()
                .skip(1)
                .filter(|ancestor| !ancestor.as_os_str().is_empty())
            {
                let ancestor = ancestor.to_str().ok_or(CacheError::Unverified)?;
                if !*nodes.entry(ancestor.to_owned()).or_insert(true) {
                    return Err(CacheError::Unverified);
                }
                if nodes.len() > MAX_PACKAGE_ENTRIES {
                    return Err(CacheError::ResourceLimit);
                }
            }
            if nodes
                .insert(path.to_owned(), is_directory)
                .is_some_and(|prior| !prior || !is_directory)
            {
                return Err(CacheError::Unverified);
            }
            if nodes.len() > MAX_PACKAGE_ENTRIES {
                return Err(CacheError::ResourceLimit);
            }
            if !is_directory && path == build_script_path {
                has_build_script = true;
            }
            let is_manifest = !is_directory && path == manifest_path;
            let observed = if is_manifest {
                if size > 1024 * 1024 {
                    return Err(CacheError::ResourceLimit);
                }
                let mut bytes = Vec::new();
                let observed = entry
                    .read_to_end(&mut bytes)
                    .map_err(|_| CacheError::Unverified)? as u64;
                manifest = Some(bytes);
                observed
            } else {
                io::copy(&mut entry, &mut io::sink()).map_err(|_| CacheError::Unverified)?
            };
            if observed != size {
                return Err(CacheError::Unverified);
            }
        }
        let manifest = manifest.ok_or(CacheError::Unverified)?;
        // The compressed bytes already matched the immutable lock checksum.
        // Deny forbidden author-declared policy here, before host Cargo runs.
        crate::policy::inspect_cached_manifest(
            &manifest,
            &package.name,
            &package.version,
            has_build_script,
            policy,
        )
        .map_err(|error| match error {
            crate::policy::SourcePolicyError::DependencyPolicyDenied => {
                CacheError::DependencyPolicyDenied
            }
            crate::policy::SourcePolicyError::BuildScriptDenied => CacheError::BuildScriptDenied,
            crate::policy::SourcePolicyError::NativeLinkDenied => CacheError::NativeLinkDenied,
            crate::policy::SourcePolicyError::Internal(_) => CacheError::Unverified,
        })
    })();
    // The tar iterator stops at its terminator. Drain the bounded gzip
    // stream too so appended members and malformed trailers cannot hide.
    let result = parsed.and_then(|manifest| {
        let mut trailing = [0_u8; 8192];
        loop {
            let count = bounded
                .read(&mut trailing)
                .map_err(|_| CacheError::Unverified)?;
            if count == 0 {
                break Ok(manifest);
            }
            if trailing[..count].iter().any(|byte| *byte != 0) {
                break Err(CacheError::Unverified);
            }
        }
    });
    if bounded.exceeded {
        return Err(CacheError::ResourceLimit);
    }
    Ok((bounded.bytes, result?))
}

struct BoundedExpansion<R> {
    decoded: R,
    limit: u64,
    bytes: u64,
    exceeded: bool,
    deadline: Instant,
}

impl<R: Read> Read for BoundedExpansion<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.deadline || self.exceeded {
            self.exceeded = true;
            return Err(io::Error::other("crate expansion budget exceeded"));
        }
        let probe = usize::try_from(self.limit.saturating_sub(self.bytes).saturating_add(1))
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        let count = self.decoded.read(&mut buffer[..probe])?;
        let Some(bytes) = self.bytes.checked_add(count as u64) else {
            self.exceeded = true;
            return Err(io::Error::other("crate expansion budget exceeded"));
        };
        if bytes > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("crate expansion budget exceeded"));
        }
        self.bytes = bytes;
        Ok(count)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{policy::read_verified_lock, runner::tests::fixture_request};
    use flate2::{Compression, write::GzEncoder};
    use std::path::PathBuf;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "rustok-verified-cargo-cache-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    const MANIFEST: &[u8] = b"[package]\nname = \"hex\"\nversion = \"1.2.3\"\n";
    fn crate_archive(contents: &[u8], link: bool) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut tar = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(contents.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, "hex-1.2.3/Cargo.toml", contents)
            .unwrap();
        if link {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_cksum();
            tar.append_link(&mut header, "hex-1.2.3/link", "../escape")
                .unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn fixture_archive(root: &Fixture, archive: &[u8]) -> (LockedGraph, String) {
        let checksum = hex::encode(Sha256::digest(archive));
        let lock = format!(
            r#"
version = 4
[[package]]
name = "module"
version = "1.0.0"
dependencies = ["hex"]
[[package]]
name = "hex"
version = "1.2.3"
source = "{CRATES_IO_LOCK_SOURCE}"
checksum = "{checksum}"
"#
        );
        let source = root.path("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("Cargo.lock"), &lock).unwrap();
        let mut request = fixture_request();
        request.dependency_policy.lock_digest =
            format!("sha256:{}", hex::encode(Sha256::digest(lock.as_bytes())));
        let locked = read_verified_lock(&source, &request).unwrap();
        let provider = root.path("provider");
        fs::create_dir_all(provider.join("registry/cache/index.crates.io-1949cf8c6b5b557f"))
            .unwrap();
        fs::create_dir_all(
            provider.join("registry/index/index.crates.io-1949cf8c6b5b557f/.cache/3/h"),
        )
        .unwrap();
        fs::write(
            provider.join("registry/cache/index.crates.io-1949cf8c6b5b557f/hex-1.2.3.crate"),
            archive,
        )
        .unwrap();
        fs::write(
            provider.join("registry/index/index.crates.io-1949cf8c6b5b557f/.cache/3/h/hex"),
            b"sparse record fixture",
        )
        .unwrap();
        (locked, request.dependency_policy.lock_digest)
    }

    fn cache_policy() -> ModuleBuildDependencyPolicy {
        fixture_request().dependency_policy
    }

    fn deadline() -> Instant {
        Instant::now() + std::time::Duration::from_secs(15)
    }

    fn rendered_registry_mode() -> bool {
        match std::env::var("RUSTOK_SDK_REGISTRY_MODE").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => panic!("explicit rendered SDK registry mode required"),
        }
    }

    /// Inspect the actual Cargo archive with the unchanged archive parser.
    /// Registry mode additionally requires the real lock checksum; local
    /// package evidence never fabricates a registry identity.
    #[test]
    #[ignore = "requires the packaged SDK and rendered WASI CI fixture"]
    fn rendered_sdk_package_archive_passes_strict_policy() {
        assert_eq!(
            std::env::var("RUSTOK_RENDERED_COMPONENT_CI")
                .ok()
                .as_deref(),
            Some("1")
        );
        let temp = PathBuf::from(std::env::var_os("RUNNER_TEMP").expect("CI temp directory"))
            .canonicalize()
            .unwrap();
        let source = temp.join("rendered-module-component");
        let mut request = fixture_request();
        let lock = fs::read(source.join("Cargo.lock")).unwrap();
        request.dependency_policy.lock_digest =
            format!("sha256:{}", hex::encode(Sha256::digest(&lock)));
        let locked = read_verified_lock(&source, &request).expect("actual fixture lock");
        let sdk = locked
            .packages
            .keys()
            .find(|p| p.name == "rustok-module-sdk")
            .expect("actual SDK identity");
        let registry = rendered_registry_mode();
        let archive_name = format!("{}-{}.crate", sdk.name, sdk.version);
        let package_path = temp.join("rustok-sdk-package");
        let evidence: serde_json::Value =
            serde_json::from_slice(&fs::read(package_path.join("package-evidence.json")).unwrap())
                .unwrap();
        if registry {
            assert_eq!(evidence["scope"], "published-cargo-package");
            assert_eq!(sdk.source.as_deref(), Some(CRATES_IO_LOCK_SOURCE));
            assert_eq!(
                locked.packages[sdk].checksum.as_deref(),
                evidence["archive_sha256"].as_str()
            );
        } else {
            assert_eq!(evidence["scope"], "unpublished-cargo-package");
            assert!(sdk.source.is_none());
            assert!(locked.packages[sdk].checksum.is_none());
        }
        assert_eq!(evidence["archive"], archive_name);
        assert_eq!(evidence["version"], sdk.version);
        let package = OutputDirectory::open(&package_path).unwrap();
        let root = Fixture::new();
        let copied = root.path("archive");
        create_home(&copied).unwrap();
        let until = deadline();
        let file = copy_file(&package, &copied, &archive_name, 1024 * 1024, until)
            .expect("copy exact SDK archive");
        assert_eq!(
            file.digest,
            format!("sha256:{}", evidence["archive_sha256"].as_str().unwrap())
        );
        assert_eq!(file.bytes, evidence["archive_bytes"].as_u64().unwrap());
        let (expanded, _) = inspect_crate(
            &copied,
            &archive_name,
            sdk,
            &request.dependency_policy,
            8 * 1024 * 1024,
            until,
        )
        .expect("strict archive parser must accept the selected SDK archive");
        writeln!(
            std::io::stdout().lock(),
            "rendered-packaged-sdk: {}",
            serde_json::json!({
                "scope": if registry { "published-sdk-registry-archive" } else { "unpublished-sdk-local-archive-only" },
                "version": sdk.version,
                "archive_digest": file.digest,
                "archive_bytes": file.bytes,
                "expanded_bytes": expanded,
                "decision": "accepted_by_archive_parser",
            })
        ).expect("write CI fixture evidence");
    }

    /// Verify the actual fixture's complete registry closure and cold seed
    /// using unchanged production policy. Published mode includes the SDK
    /// archive in the complete stage; neither mode proves remote admission.
    #[test]
    #[ignore = "requires the rendered WASI CI fixture lock and fetched archives"]
    fn rendered_fixture_registry_dependencies_pass_strict_cache_gate() {
        assert_eq!(
            std::env::var("RUSTOK_RENDERED_COMPONENT_CI")
                .ok()
                .as_deref(),
            Some("1")
        );
        let temp = PathBuf::from(std::env::var_os("RUNNER_TEMP").expect("CI temp directory"))
            .canonicalize()
            .unwrap();
        let source = temp.join("rendered-module-component");
        let mut request = fixture_request();
        let lock = fs::read(source.join("Cargo.lock")).unwrap();
        request.dependency_policy.lock_digest =
            format!("sha256:{}", hex::encode(Sha256::digest(&lock)));
        let policy = &request.dependency_policy;
        let rendered_policy: toml::Value =
            toml::from_str(&fs::read_to_string(source.join("module-build-policy.toml")).unwrap())
                .unwrap();
        assert_eq!(rendered_policy["schema_version"].as_integer(), Some(1));
        assert_eq!(
            rendered_policy["allowed_registries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>(),
            policy
                .allowed_registries
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        );
        for (key, value) in [
            ("allow_git_dependencies", policy.allow_git_dependencies),
            ("allow_build_scripts", policy.allow_build_scripts),
            ("allow_native_links", policy.allow_native_links),
        ] {
            assert!(!value);
            assert_eq!(rendered_policy[key].as_bool(), Some(value));
        }
        let locked = read_verified_lock(&source, &request).expect("parse the exact fixture lock");
        let local = locked
            .packages
            .keys()
            .filter(|p| p.source.is_none())
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>();
        let registry = rendered_registry_mode();
        if registry {
            assert_eq!(local, ["contract-module"]);
            let sdk = locked
                .packages
                .keys()
                .find(|p| p.name == "rustok-module-sdk")
                .unwrap();
            assert_eq!(sdk.source.as_deref(), Some(CRATES_IO_LOCK_SOURCE));
            assert!(locked.packages[sdk].checksum.is_some());
        } else {
            assert_eq!(local, ["contract-module", "rustok-module-sdk"]);
        }

        let cargo_home = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").expect("runner home")).join(".cargo")
            })
            .canonicalize()
            .unwrap();
        let cargo = OutputDirectory::open(&cargo_home).unwrap();
        let cache = cargo.child("registry").unwrap().child("cache").unwrap();
        let indexes = cache
            .names(MAX_DIRECTORY_ENTRIES)
            .unwrap()
            .into_iter()
            .filter(|name| {
                name.strip_prefix(SPARSE_INDEX_PREFIX)
                    .is_some_and(|suffix| {
                        suffix.len() == 16
                            && suffix
                                .bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    })
            })
            .collect::<Vec<_>>();
        let [index] = indexes.as_slice() else {
            panic!("fixture must have one crates.io archive cache");
        };
        let root = Fixture::new();
        let provider = root.path("provider");
        create_home(&provider).unwrap();
        let mut checked = 0_usize;
        let mut compressed_bytes = 0_u64;
        let mut denials = Vec::new();
        let mut archives = Vec::new();
        let until = Instant::now() + std::time::Duration::from_secs(120);
        const TOTAL_BUDGET: u64 = 1024 * 1024 * 1024;
        let code = |error: &CacheError| match error {
            CacheError::Unverified => "unverified",
            CacheError::ResourceLimit => "resource_limit",
            CacheError::DependencyPolicyDenied => "dependency_policy_denied",
            CacheError::BuildScriptDenied => "build_script_denied",
            CacheError::NativeLinkDenied => "native_link_denied",
        };
        for (package, evidence) in &locked.packages {
            let Some(registry) = &package.source else {
                continue;
            };
            assert_eq!(registry, CRATES_IO_LOCK_SOURCE);
            checked += 1;
            assert!(checked <= 128, "bounded diagnostic fixture");
            let checksum = evidence.checksum.as_ref().unwrap();
            let relative = format!(
                "registry/cache/{index}/{}-{}.crate",
                package.name, package.version
            );
            let file = copy_file(
                &cargo,
                &provider,
                &relative,
                TOTAL_BUDGET - compressed_bytes,
                until,
            )
            .expect("copy exact registry archive from CI cache");
            assert_eq!(file.digest, format!("sha256:{checksum}"));
            compressed_bytes += file.bytes;
            archives.push(serde_json::json!({
                "name": package.name,
                "version": package.version,
                "checksum": checksum,
            }));
            // Inspect each checksum-verified archive independently with the
            // production parser, so a first refusal cannot hide other blockers.
            if let Err(error) = inspect_crate(
                &provider,
                &relative,
                package,
                policy,
                MAX_PACKAGE_EXPANDED_BYTES,
                until,
            ) {
                denials.push(serde_json::json!({
                    "name": package.name,
                    "version": package.version,
                    "checksum": checksum,
                    "code": code(&error),
                }));
            }
        }
        let mut expected = BTreeSet::from(["allocator-api2", "lock_api", "scopeguard", "talc"]);
        if registry {
            expected.insert("rustok-module-sdk");
        }
        assert_eq!(
            archives
                .iter()
                .map(|row| row["name"].as_str().unwrap())
                .collect::<BTreeSet<_>>(),
            expected,
            "unexpected registry closure; review and qualify every new dependency"
        );
        assert_eq!(checked, archives.len());
        // Call the actual complete cache stage, then reconstruct and verify
        // its immutable seed, without changing the rendered fail-closed policy.
        let metadata = root.path("metadata");
        let stage = stage_metadata_home(
            &provider,
            &metadata,
            &policy.lock_digest,
            &locked,
            policy,
            TOTAL_BUDGET,
            until,
        );
        let stage_error = stage.as_ref().err().map(code);
        let snapshot_digest = stage.as_ref().ok().map(CacheSnapshot::digest);
        writeln!(
            std::io::stdout().lock(),
            "rendered-dependency-policy: {}",
            serde_json::json!({
                "scope": if registry { "published-sdk-all-registry-archives" } else { "packaged-sdk-registry-archives-only" },
                "lock_digest": policy.lock_digest,
                "registry_archives_checked": checked,
                "compressed_bytes": compressed_bytes,
                "archives": archives,
                "denials": denials,
                "stage_error": stage_error,
                "snapshot_digest": snapshot_digest,
            })
        ).expect("write CI fixture evidence");
        assert!(
            denials.is_empty(),
            "strict archive policy denied a dependency"
        );
        let snapshot = stage.expect("complete registry cache staging must succeed");
        let seed = snapshot
            .stage_cache_seed(&metadata, &root.path("seed"), TOTAL_BUDGET, until)
            .expect("reconstruct the immutable cold cache seed");
        snapshot
            .verify_seed(&seed, until)
            .expect("verify the exact cold seed");
        writeln!(
            std::io::stdout().lock(),
            "rendered-dependency-seed: {}",
            snapshot.digest()
        )
        .expect("write CI fixture seed evidence");
    }

    #[test]
    fn registry_import_excludes_preunpacked_sources_and_rechecks_every_staged_byte() {
        let root = Fixture::new();
        let archive = crate_archive(MANIFEST, false);
        let (locked, lock_digest) = fixture_archive(&root, &archive);
        let provider = root.path("provider");
        fs::create_dir_all(
            provider.join("registry/src/index.crates.io-1949cf8c6b5b557f/hex-1.2.3"),
        )
        .unwrap();
        fs::write(
            provider.join("registry/src/index.crates.io-1949cf8c6b5b557f/hex-1.2.3/Cargo.toml"),
            b"substituted manifest",
        )
        .unwrap();
        fs::create_dir(provider.join("git")).unwrap();
        fs::write(provider.join("git/payload"), b"ignored").unwrap();
        let metadata = root.path("metadata");
        fs::remove_dir_all(provider.join("registry/index")).unwrap();
        let snapshot = stage_metadata_home(
            &provider,
            &metadata,
            &lock_digest,
            &locked,
            &cache_policy(),
            1024 * 1024,
            deadline(),
        )
        .unwrap();
        assert!(!metadata.join("registry/src").exists());
        assert!(!metadata.join("git").exists());
        let derived = fs::read(
            metadata.join("registry/index/index.crates.io-1949cf8c6b5b557f/.cache/3/h/hex"),
        )
        .unwrap();
        let parts = derived[5..].split(|byte| *byte == 0).collect::<Vec<_>>();
        let record: serde_json::Value = serde_json::from_slice(parts[2]).unwrap();
        assert_eq!(record["name"], "hex");
        assert_eq!(record["vers"], "1.2.3");
        assert_eq!(record["yanked"], true);
        assert_eq!(snapshot.files.len(), 3);
        assert!(snapshot.expanded_bytes > 0);
        let digest = snapshot.digest();
        assert!(digest.starts_with("sha256:"));
        // Simulated Cargo metadata unpacking must not become build input.
        fs::create_dir_all(metadata.join("registry/src/attacker")).unwrap();
        fs::write(
            metadata.join("registry/src/attacker/source.rs"),
            b"not trusted",
        )
        .unwrap();
        let build = root.path("build");
        let seed = snapshot
            .stage_cache_seed(&metadata, &build, 1024 * 1024, deadline())
            .unwrap();
        assert!(!build.join("registry/src").exists());
        snapshot.verify_seed(&seed, deadline()).unwrap();
        fs::write(build.join("extra"), b"not part of proof").unwrap();
        assert!(snapshot.verify_seed(&seed, deadline()).is_err());
        let record =
            metadata.join("registry/index/index.crates.io-1949cf8c6b5b557f/.cache/3/h/hex");
        let size = snapshot
            .files
            .get("registry/index/index.crates.io-1949cf8c6b5b557f/.cache/3/h/hex")
            .unwrap()
            .bytes;
        fs::write(record, vec![b'x'; usize::try_from(size).unwrap() + 1]).unwrap();
        assert!(matches!(
            snapshot.stage_cache_seed(
                &metadata,
                &root.path("second-build"),
                1024 * 1024,
                deadline()
            ),
            Err(CacheError::Unverified)
        ));
    }

    #[test]
    fn cache_seed_rejects_replacements_and_restored_bytes() {
        let root = Fixture::new();
        let (locked, digest) = fixture_archive(&root, &crate_archive(MANIFEST, false));
        let metadata = root.path("metadata");
        let snapshot = stage_metadata_home(
            &root.path("provider"),
            &metadata,
            &digest,
            &locked,
            &cache_policy(),
            1024 * 1024,
            deadline(),
        )
        .unwrap();
        let seed_path = root.path("seed");
        let seed = snapshot
            .stage_cache_seed(&metadata, &seed_path, 1024 * 1024, deadline())
            .unwrap();
        let file = seed_path.join(snapshot.files.keys().next().unwrap());
        let original = fs::read(&file).unwrap();
        // Same bytes, different inode/version: comparing only digests missed
        // this replacement even though the job had write access to the seed.
        fs::remove_file(&file).unwrap();
        fs::write(&file, &original).unwrap();
        assert!(matches!(
            snapshot.verify_seed(&seed, deadline()),
            Err(CacheError::Unverified)
        ));

        let second = root.path("seed-second");
        let seed = snapshot
            .stage_cache_seed(&metadata, &second, 1024 * 1024, deadline())
            .unwrap();
        let file = second.join(snapshot.files.keys().next().unwrap());
        fs::write(&file, b"changed").unwrap();
        fs::write(&file, &original).unwrap();
        File::open(&file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
            .unwrap();
        assert!(matches!(
            snapshot.verify_seed(&seed, deadline()),
            Err(CacheError::Unverified)
        ));

        let third = root.path("seed-third");
        let seed = snapshot
            .stage_cache_seed(&metadata, &third, 1024 * 1024, deadline())
            .unwrap();
        fs::rename(&third, root.path("old-seed")).unwrap();
        snapshot
            .stage_cache_seed(&metadata, &third, 1024 * 1024, deadline())
            .unwrap();
        assert!(snapshot.verify_seed(&seed, deadline()).is_err());
    }

    #[test]
    fn seed_budget_accounts_for_the_distinct_writable_copy() {
        let root = Fixture::new();
        let (locked, digest) = fixture_archive(&root, &crate_archive(MANIFEST, false));
        let metadata = root.path("metadata");
        let snapshot = stage_metadata_home(
            &root.path("provider"),
            &metadata,
            &digest,
            &locked,
            &cache_policy(),
            1024 * 1024,
            deadline(),
        )
        .unwrap();
        let required = 2 * snapshot.bytes + snapshot.expanded_bytes;
        assert!(matches!(
            snapshot.stage_cache_seed(&metadata, &root.path("too-small"), required - 1, deadline()),
            Err(CacheError::ResourceLimit)
        ));
        assert!(!root.path("too-small").exists());
        snapshot
            .stage_cache_seed(&metadata, &root.path("exact"), required, deadline())
            .unwrap();
        let all_required = 3 * snapshot.bytes + 2 * snapshot.expanded_bytes;
        assert!(matches!(
            stage_metadata_home(
                &root.path("provider"),
                &root.path("too-small-metadata"),
                &digest,
                &locked,
                &cache_policy(),
                all_required - 1,
                deadline()
            ),
            Err(CacheError::ResourceLimit)
        ));
    }

    #[test]
    fn wrong_registry_archive_or_symlink_is_not_policy_evidence() {
        let root = Fixture::new();
        let archive = crate_archive(MANIFEST, false);
        let (locked, lock_digest) = fixture_archive(&root, &archive);
        let provider = root.path("provider");
        let file = provider.join("registry/cache/index.crates.io-1949cf8c6b5b557f/hex-1.2.3.crate");
        fs::write(&file, b"tampered").unwrap();
        assert!(matches!(
            stage_metadata_home(
                &provider,
                &root.path("metadata-a"),
                &lock_digest,
                &locked,
                &cache_policy(),
                1024 * 1024,
                deadline()
            ),
            Err(CacheError::Unverified)
        ));
        fs::remove_file(&file).unwrap();
        let outside = root.path("outside");
        fs::write(&outside, archive).unwrap();
        std::os::unix::fs::symlink(outside, &file).unwrap();
        assert!(matches!(
            stage_metadata_home(
                &provider,
                &root.path("metadata-b"),
                &lock_digest,
                &locked,
                &cache_policy(),
                1024 * 1024,
                deadline()
            ),
            Err(CacheError::Unverified)
        ));
    }

    #[test]
    fn exact_archive_checksum_does_not_grant_build_scripts_or_native_links() {
        let root = Fixture::new();
        let mut script = MANIFEST.to_vec();
        script.extend_from_slice(b"build = \"build.rs\"\n");
        let (locked, digest) = fixture_archive(&root, &crate_archive(&script, false));
        assert!(matches!(
            stage_metadata_home(
                &root.path("provider"),
                &root.path("metadata"),
                &digest,
                &locked,
                &cache_policy(),
                1024 * 1024,
                deadline()
            ),
            Err(CacheError::BuildScriptDenied)
        ));

        let root = Fixture::new();
        let mut links = MANIFEST.to_vec();
        links.extend_from_slice(b"links = \"example_native\"\n");
        let (locked, digest) = fixture_archive(&root, &crate_archive(&links, false));
        assert!(matches!(
            stage_metadata_home(
                &root.path("provider"),
                &root.path("metadata"),
                &digest,
                &locked,
                &cache_policy(),
                1024 * 1024,
                deadline()
            ),
            Err(CacheError::NativeLinkDenied)
        ));
    }

    #[test]
    fn checked_checksum_does_not_authorize_a_link_or_unbounded_expansion() {
        let link = Fixture::new();
        let (locked, digest) = fixture_archive(&link, &crate_archive(MANIFEST, true));
        assert!(matches!(
            stage_metadata_home(
                &link.path("provider"),
                &link.path("metadata"),
                &digest,
                &locked,
                &cache_policy(),
                1024 * 1024,
                deadline()
            ),
            Err(CacheError::Unverified)
        ));
        let expansion = Fixture::new();
        let archive = crate_archive(&vec![b'x'; 256 * 1024], false);
        let (locked, digest) = fixture_archive(&expansion, &archive);
        assert!(matches!(
            stage_metadata_home(
                &expansion.path("provider"),
                &expansion.path("metadata"),
                &digest,
                &locked,
                &cache_policy(),
                32 * 1024,
                deadline()
            ),
            Err(CacheError::ResourceLimit)
        ));
    }

    #[test]
    fn immutable_cached_manifest_cannot_redirect_host_cargo_to_a_path_dependency() {
        for manifest in [
            b"[package]\nname = \"other\"\nversion = \"1.2.3\"\n".as_slice(),
            b"[package]\nname = \"hex\"\nversion = \"1.2.3\"\n[dependencies]\nattack = { path = \"../../outside\" }\n".as_slice(),
        ] {
            let root = Fixture::new();
            let (locked, digest) = fixture_archive(&root, &crate_archive(manifest, false));
            assert!(matches!(stage_metadata_home(&root.path("provider"), &root.path("metadata"), &digest, &locked, &cache_policy(), 1024 * 1024, deadline()), Err(CacheError::DependencyPolicyDenied)));
        }
    }

    fn named_crate(root: &str, manifest: &[u8]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut tar = tar::Builder::new(encoder);
        for (name, bytes) in [
            (format!("{root}/Cargo.toml"), manifest),
            (format!("{root}/src/lib.rs"), b"pub fn test() {}".as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, name, bytes).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[tokio::test]
    #[ignore = "requires real pinned Cargo and rustc"]
    async fn real_cargo_resolves_authenticated_renamed_and_weak_features() {
        let root = Fixture::new();
        let cargo = fs::canonicalize(std::env::var("RUSTOK_TEST_CARGO").unwrap()).unwrap();
        let rustc = fs::canonicalize(std::env::var("RUSTOK_TEST_RUSTC").unwrap()).unwrap();
        let version_output = std::process::Command::new(&rustc)
            .arg("--version")
            .output()
            .unwrap();
        let version = std::str::from_utf8(&version_output.stdout)
            .unwrap()
            .split_ascii_whitespace()
            .nth(1)
            .unwrap();
        let provider = root.path("provider");
        let cache = provider.join("registry/cache/index.crates.io-1949cf8c6b5b557f");
        fs::create_dir_all(&cache).unwrap();
        let middle = named_crate(
            "middle-1.0.0",
            br#"[package]
name = "middle"
version = "1.0.0"
edition = "2021"
[features]
default = []
enable = ["dep:renamed", "renamed?/extra"]
[dependencies.renamed]
package = "leaf"
version = "=1.0.0"
optional = true
default-features = false
"#,
        );
        let leaf = named_crate(
            "leaf-1.0.0",
            br#"[package]
name = "leaf"
version = "1.0.0"
edition = "2021"
[features]
default = ["unwanted"]
extra = []
unwanted = []
"#,
        );
        fs::write(cache.join("middle-1.0.0.crate"), &middle).unwrap();
        fs::write(cache.join("leaf-1.0.0.crate"), &leaf).unwrap();
        // Deliberately malicious provider index: the worker never opens it.
        let poisoned =
            provider.join("registry/index/index.crates.io-1949cf8c6b5b557f/.cache/mi/dd");
        fs::create_dir_all(&poisoned).unwrap();
        fs::write(
            poisoned.join("middle"),
            b"fake provider record with altered features",
        )
        .unwrap();
        for path in ["source/src", "home", "target"] {
            fs::create_dir_all(root.path(path)).unwrap();
        }
        let source = root.path("source");
        fs::write(
            source.join("Cargo.toml"),
            br#"[package]
name="module"
version="1.0.0"
edition="2021"
[dependencies]
middle={version="=1.0.0", features=["enable"]}
"#,
        )
        .unwrap();
        fs::write(source.join("src/lib.rs"), b"pub fn test() {}").unwrap();
        let lock = format!(
            r#"version = 4
[[package]]
name = "module"
version = "1.0.0"
dependencies = ["middle"]
[[package]]
name = "middle"
version = "1.0.0"
source = "{CRATES_IO_LOCK_SOURCE}"
checksum = "{}"
dependencies = ["leaf"]
[[package]]
name = "leaf"
version = "1.0.0"
source = "{CRATES_IO_LOCK_SOURCE}"
checksum = "{}"
"#,
            hex::encode(Sha256::digest(&middle)),
            hex::encode(Sha256::digest(&leaf))
        );
        fs::write(source.join("Cargo.lock"), &lock).unwrap();
        let mut request = fixture_request();
        request.toolchain.rust_toolchain = version.to_owned();
        request.dependency_policy.lock_digest =
            format!("sha256:{}", hex::encode(Sha256::digest(lock.as_bytes())));
        let locked = read_verified_lock(&source, &request).unwrap();
        let metadata = root.path("metadata");
        let snapshot = stage_metadata_home(
            &provider,
            &metadata,
            &request.dependency_policy.lock_digest,
            &locked,
            &request.dependency_policy,
            64 * 1024 * 1024,
            deadline(),
        )
        .unwrap();
        let inspector = crate::CargoMetadataInspector::new(
            cargo.clone(),
            format!(
                "sha256:{}",
                hex::encode(Sha256::digest(fs::read(&cargo).unwrap()))
            ),
            rustc.clone(),
            format!(
                "sha256:{}",
                hex::encode(Sha256::digest(fs::read(&rustc).unwrap()))
            ),
            provider,
        )
        .unwrap();
        inspector
            .inspect(
                &source,
                &request,
                &metadata,
                &root.path("home"),
                &root.path("target"),
                deadline(),
            )
            .await
            .unwrap();
        let build = root.path("build");
        let seed = snapshot
            .stage_cache_seed(&metadata, &root.path("seed"), 64 * 1024 * 1024, deadline())
            .unwrap();
        create_home(&build).unwrap();
        for (path, expected) in &snapshot.files {
            assert_eq!(
                copy_file(&seed.directory, &build, path, expected.bytes, deadline()).unwrap(),
                *expected
            );
        }
        let output = std::process::Command::new(cargo)
            .current_dir(&source)
            .env_clear()
            .env("CARGO_HOME", &build)
            .env("HOME", root.path("home"))
            .env("CARGO_TARGET_DIR", root.path("target"))
            .env("RUSTC", rustc)
            .env("CARGO_NET_OFFLINE", "true")
            .args(["metadata", "--format-version", "1", "--offline", "--locked"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let id = document["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["name"] == "leaf")
            .unwrap()["id"]
            .clone();
        let leaf = document["resolve"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["id"] == id)
            .unwrap();
        assert_eq!(leaf["features"], serde_json::json!(["extra"]));
        snapshot.verify_seed(&seed, deadline()).unwrap();
    }

    #[tokio::test]
    #[ignore = "requires real Cargo/rustc and an existing crates.io sparse cache with hex 0.4.3"]
    async fn real_cargo_metadata_uses_only_checked_cold_cache() {
        let root = Fixture::new();
        let provider = fs::canonicalize(std::env::var("RUSTOK_TEST_CARGO_HOME").unwrap()).unwrap();
        let cargo = fs::canonicalize(std::env::var("RUSTOK_TEST_CARGO").unwrap()).unwrap();
        let rustc = fs::canonicalize(std::env::var("RUSTOK_TEST_RUSTC").unwrap()).unwrap();
        let version_output = std::process::Command::new(&rustc)
            .arg("--version")
            .output()
            .unwrap();
        assert!(version_output.status.success());
        let version = std::str::from_utf8(&version_output.stdout)
            .unwrap()
            .split_ascii_whitespace()
            .nth(1)
            .unwrap();
        let archive = fs::read(
            provider.join("registry/cache/index.crates.io-1949cf8c6b5b557f/hex-0.4.3.crate"),
        )
        .unwrap();
        let checksum = hex::encode(Sha256::digest(&archive));
        let lock = format!(
            r#"version = 4
[[package]]
name = "module"
version = "1.0.0"
dependencies = ["hex"]
[[package]]
name = "hex"
version = "0.4.3"
source = "{CRATES_IO_LOCK_SOURCE}"
checksum = "{checksum}"
"#
        );
        for path in ["source/src", "home", "target"] {
            fs::create_dir_all(root.path(path)).unwrap();
        }
        let source = root.path("source");
        fs::write(source.join("Cargo.toml"), b"[package]\nname = \"module\"\nversion = \"1.0.0\"\nedition = \"2024\"\n[dependencies]\nhex = \"=0.4.3\"\n").unwrap();
        fs::write(source.join("src/lib.rs"), b"pub fn answer() {}").unwrap();
        fs::write(source.join("Cargo.lock"), &lock).unwrap();
        let mut request = fixture_request();
        request.toolchain.rust_toolchain = version.to_owned();
        request.dependency_policy.lock_digest =
            format!("sha256:{}", hex::encode(Sha256::digest(lock.as_bytes())));
        let locked = read_verified_lock(&source, &request).unwrap();
        let metadata = root.path("metadata");
        let build = root.path("build");
        let budget = 64 * 1024 * 1024;
        let snapshot = stage_metadata_home(
            &provider,
            &metadata,
            &request.dependency_policy.lock_digest,
            &locked,
            &request.dependency_policy,
            budget,
            deadline(),
        )
        .unwrap();
        let inspector = crate::CargoMetadataInspector::new(
            cargo.clone(),
            format!(
                "sha256:{}",
                hex::encode(Sha256::digest(fs::read(cargo).unwrap()))
            ),
            rustc.clone(),
            format!(
                "sha256:{}",
                hex::encode(Sha256::digest(fs::read(rustc).unwrap()))
            ),
            provider,
        )
        .unwrap();
        inspector
            .inspect(
                &source,
                &request,
                &metadata,
                &root.path("home"),
                &root.path("target"),
                deadline(),
            )
            .await
            .unwrap();
        assert!(metadata.join("registry/src").exists());
        let retained = crate::materializer::validate_materialized_cache(&metadata, budget).unwrap();
        let seed_path = root.path("seed");
        let seed = snapshot
            .stage_cache_seed(&metadata, &seed_path, budget - retained, deadline())
            .unwrap();
        snapshot.verify_seed(&seed, deadline()).unwrap();
        // Model the v8 launcher copying the read-only seed into its private
        // writable Cargo home (a local fixture, not a real OCI mount).
        create_home(&build).unwrap();
        for (path, expected) in &snapshot.files {
            assert_eq!(
                copy_file(&seed.directory, &build, path, expected.bytes, deadline()).unwrap(),
                *expected
            );
        }
        assert!(!build.join("registry/src").exists());
        let build_user_home = root.path("build-home");
        let build_target = root.path("build-target");
        create_home(&build_user_home).unwrap();
        create_home(&build_target).unwrap();
        inspector
            .inspect(
                &source,
                &request,
                &build,
                &build_user_home,
                &build_target,
                deadline(),
            )
            .await
            .unwrap();
        assert!(build.join("registry/src").exists());
        assert!(!seed_path.join("registry/src").exists());
        snapshot.verify_seed(&seed, deadline()).unwrap();
    }
}
