use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::output::{FileVersion, OutputDirectory, OutputError, verify_exact_tree};
use rustok_build_source::{ArchiveLimits, CasArchiveError, CasArchiveStore, SourceTreeManifest};
use rustok_modules::ModuleBuildRequest;
use tokio::time::Instant;

pub(crate) const MAX_SOURCE_ARCHIVE_ENTRIES: u32 = 16_384;

/// Deployment-mounted read-only source archive materializer.
///
/// A request may identify source only as `cas://sha256:<hex>`. The matching
/// `<hex>.tar` blob must be present under the fixed source root. This module
/// never receives a storage client or a request-selected filesystem path.
#[derive(Debug)]
pub struct SourceMaterializer {
    source_store: CasArchiveStore,
    workspace_root: PathBuf,
}

/// Source materialization outcome that the worker can map to a terminal build
/// result without pretending an immutable source-policy violation is a
/// retryable transport outage.
#[derive(Debug, thiserror::Error)]
pub enum SourceMaterializationError {
    #[error("source archive digest mismatch")]
    DigestMismatch,
    #[error("unsafe source archive rejected by policy")]
    UnsafeArchive,
    #[error("source materialization resource limit exceeded")]
    ResourceLimit,
    #[error("internal source materialization failure: {0}")]
    Internal(String),
}

impl SourceMaterializer {
    pub fn new(source_root: PathBuf, workspace_root: PathBuf) -> Result<Self, String> {
        let source_store = CasArchiveStore::new(source_root).map_err(|error| error.to_string())?;
        let workspace_root = canonical_directory(workspace_root, "module build workdir")?;
        if paths_overlap(source_store.root(), &workspace_root) {
            return Err("module build source CAS and writable workspace must be disjoint".into());
        }
        Ok(Self {
            source_store,
            workspace_root,
        })
    }

    pub(crate) fn validate_cache_root(&self, cargo_home: &Path) -> Result<(), String> {
        if paths_overlap(self.source_store.root(), cargo_home)
            || paths_overlap(&self.workspace_root, cargo_home)
        {
            return Err(
                "module build default Cargo home must be disjoint from source CAS and workspace"
                    .into(),
            );
        }
        Ok(())
    }

    pub(crate) fn is_ready(&self) -> bool {
        [self.source_store.root(), self.workspace_root.as_path()]
            .into_iter()
            .all(|root| {
                canonical_directory(root.to_path_buf(), "module build root")
                    .is_ok_and(|path| path == root)
            })
    }

    pub(crate) async fn reserve(
        &self,
        request: &ModuleBuildRequest,
    ) -> Result<AttemptWorkspace, String> {
        let workspace_root = self.workspace_root.clone();
        let request_id = request.request_id;
        let attempt = request.attempt;
        tokio::task::spawn_blocking(move || {
            AttemptWorkspace::reserve(&workspace_root, request_id, attempt)
        })
        .await
        .map_err(|_| "module build attempt reservation unconfirmed".to_string())?
    }

    /// Read-only lookup; never creates an attempt, even if this replica has
    /// never seen the request. Absence is local uncertainty, not no-effect proof.
    pub(crate) async fn find_existing(
        &self,
        request: &ModuleBuildRequest,
    ) -> Result<Option<AttemptWorkspace>, String> {
        let workspace_root = self.workspace_root.clone();
        let request_id = request.request_id;
        let attempt = request.attempt;
        tokio::task::spawn_blocking(move || {
            AttemptWorkspace::existing(&workspace_root, request_id, attempt)
        })
        .await
        .map_err(|_| "module build receipt lookup unconfirmed".to_string())?
    }

    pub(crate) async fn materialize(
        &self,
        request: &ModuleBuildRequest,
        workspace: &AttemptWorkspace,
        deadline: Instant,
    ) -> Result<MaterializedSource, SourceMaterializationError> {
        self.materialize_in(request, workspace, false, deadline)
            .await
    }

    /// Give the network-scoped launcher its own exact source copy and scratch
    /// directory. The final build source does not yet exist at this boundary.
    pub(crate) async fn materialize_dependency_source(
        &self,
        request: &ModuleBuildRequest,
        workspace: &AttemptWorkspace,
        deadline: Instant,
    ) -> Result<MaterializedSource, SourceMaterializationError> {
        self.materialize_in(request, workspace, true, deadline)
            .await
    }

    async fn materialize_in(
        &self,
        request: &ModuleBuildRequest,
        workspace: &AttemptWorkspace,
        dependency: bool,
        deadline: Instant,
    ) -> Result<MaterializedSource, SourceMaterializationError> {
        if !workspace.is_new {
            return Err(SourceMaterializationError::Internal(
                "existing build attempt cannot materialize source again".into(),
            ));
        }
        let source_store = self.source_store.clone();
        let job_dir = if dependency {
            workspace.root.join("dependency")
        } else {
            workspace.job_dir.clone()
        };
        let source_reference = request.source.reference.clone();
        let source_digest = request.source.digest.clone();
        let disk_limit = request.limits.disk_bytes;
        tokio::task::spawn_blocking(move || {
            if dependency {
                create_private_directory(&job_dir).map_err(|_| {
                    SourceMaterializationError::Internal(
                        "could not reserve dependency source directory".into(),
                    )
                })?;
            }
            materialize_archive(
                source_store,
                job_dir,
                &source_reference,
                &source_digest,
                disk_limit,
                deadline,
            )
        })
        .await
        .map_err(|error| {
            SourceMaterializationError::Internal(format!("source materializer failed: {error}"))
        })?
    }
}

/// Exclusive local request/attempt fence. The job path is distinct from the
/// worker-owned terminal replay record and is never recreated or removed by
/// cancellation, concurrent delivery, or a later attempt.
#[derive(Debug)]
pub(crate) struct AttemptWorkspace {
    pub(crate) root: PathBuf,
    pub(crate) directory: OutputDirectory,
    pub(crate) pending_receipt: Option<fs::File>,
    pub(crate) job_dir: PathBuf,
    pub(crate) is_new: bool,
    pub(crate) external_started: bool,
}

impl AttemptWorkspace {
    pub(crate) fn cleanup_unstarted(&self, retain_fence: bool) -> Result<(), String> {
        if !self.is_new || self.external_started {
            return Err("cannot clean an existing or externally started build attempt".into());
        }
        self.verify_root().map_err(|error| error.to_string())?;
        if !retain_fence {
            return fs::remove_dir_all(&self.root)
                .map_err(|_| "could not clean unstarted module build attempt".into());
        }
        fs::remove_dir_all(&self.job_dir)
            .map_err(|_| "could not clean unstarted module build job".to_string())?;
        for name in ["dependency", "metadata"] {
            match fs::remove_dir_all(self.root.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(format!("could not clean unstarted {name} directory")),
            }
        }
        Ok(())
    }

    pub(crate) fn verify_root(&self) -> Result<(), OutputError> {
        self.directory.verify_private()?;
        self.directory.ensure_current_path(&self.root)
    }

    fn existing(
        workspace_root: &Path,
        request_id: uuid::Uuid,
        attempt: u32,
    ) -> Result<Option<Self>, String> {
        let root = attempt_root(workspace_root, request_id, attempt)?;
        match fs::symlink_metadata(&root) {
            Ok(_) => {
                let directory =
                    OutputDirectory::open_private(&root).map_err(|error| error.to_string())?;
                Ok(Some(Self {
                    job_dir: root.join("job"),
                    root,
                    directory,
                    pending_receipt: None,
                    is_new: false,
                    external_started: true,
                }))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("could not inspect existing module build attempt".into()),
        }
    }

    pub(crate) fn reserve(
        workspace_root: &Path,
        request_id: uuid::Uuid,
        attempt: u32,
    ) -> Result<Self, String> {
        let root = attempt_root(workspace_root, request_id, attempt)?;
        let job_dir = root.join("job");
        let (is_new, directory, pending_receipt) = match create_private_directory(&root) {
            Ok(()) => {
                let directory =
                    OutputDirectory::open_private(&root).map_err(|error| error.to_string())?;
                fs::File::open(workspace_root)
                    .and_then(|directory| directory.sync_all())
                    .map_err(|_| "could not persist module build attempt fence".to_string())?;
                create_private_directory(&job_dir)
                    .map_err(|_| "could not create module build job directory".to_string())?;
                directory
                    .ensure_current_path(&root)
                    .map_err(|error| error.to_string())?;
                directory.sync().map_err(|error| error.to_string())?;
                directory
                    .ensure_current_path(&root)
                    .map_err(|error| error.to_string())?;
                let pending_receipt = directory.prepare_private_receipt().map_err(|error| {
                    format!("private terminal receipt storage unavailable: {error}")
                })?;
                directory
                    .ensure_current_path(&root)
                    .map_err(|error| error.to_string())?;
                (true, directory, Some(pending_receipt))
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let directory =
                    OutputDirectory::open_private(&root).map_err(|error| error.to_string())?;
                (false, directory, None)
            }
            Err(_) => return Err("could not reserve module build attempt directory".into()),
        };
        Ok(Self {
            root,
            directory,
            pending_receipt,
            job_dir,
            is_new,
            external_started: false,
        })
    }
}

fn attempt_root(
    workspace_root: &Path,
    request_id: uuid::Uuid,
    attempt: u32,
) -> Result<PathBuf, String> {
    // Never adopt a bare request-ID path left by an old worker.
    match fs::symlink_metadata(workspace_root.join(request_id.to_string())) {
        Ok(_) => return Err("legacy module build workspace requires reconciliation".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("could not inspect legacy module build workspace".into()),
    }
    Ok(workspace_root.join(format!("{request_id}-attempt-{attempt}")))
}

fn create_private_directory(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// One newly materialized source. No destructive Drop: a cancelled future
/// cannot prove the container, materializer or other child stopped writing.
#[derive(Debug)]
pub(crate) struct MaterializedSource {
    job_dir: PathBuf,
    source_dir: PathBuf,
    extracted_bytes: u64,
    tree: Arc<VerifiedSourceTree>,
}

#[derive(Debug)]
struct VerifiedSourceTree {
    path: PathBuf,
    directory: OutputDirectory,
    expected: SourceTreeManifest,
    versions: BTreeMap<PathBuf, FileVersion>,
}

impl VerifiedSourceTree {
    fn capture(
        path: &Path,
        expected: SourceTreeManifest,
        deadline: Instant,
    ) -> Result<Self, OutputError> {
        let directory = OutputDirectory::open(path)?;
        let versions = verify_exact_tree(
            &directory,
            &expected,
            MAX_SOURCE_ARCHIVE_ENTRIES as usize,
            deadline,
        )?;
        directory.ensure_current_path(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            directory,
            expected,
            versions,
        })
    }

    fn verify(&self, deadline: Instant) -> Result<(), OutputError> {
        self.directory.ensure_current_path(&self.path)?;
        let observed = verify_exact_tree(
            &self.directory,
            &self.expected,
            MAX_SOURCE_ARCHIVE_ENTRIES as usize,
            deadline,
        )?;
        self.directory.ensure_current_path(&self.path)?;
        if observed != self.versions {
            return Err(OutputError::Invalid);
        }
        Ok(())
    }
}

impl MaterializedSource {
    pub(crate) fn source_dir(&self) -> &Path {
        &self.source_dir
    }

    pub(crate) fn job_dir(&self) -> &Path {
        &self.job_dir
    }
    pub(crate) fn extracted_bytes(&self) -> u64 {
        self.extracted_bytes
    }

    pub(crate) async fn verify_tree(&self, deadline: Instant) -> Result<(), String> {
        let tree = Arc::clone(&self.tree);
        tokio::task::spawn_blocking(move || tree.verify(deadline))
            .await
            .map_err(|_| "source tree verification unconfirmed".to_string())?
            .map_err(|error| format!("source tree changed or cannot be verified: {error}"))
    }
}

fn materialize_archive(
    source_store: CasArchiveStore,
    job_dir: PathBuf,
    source_reference: &str,
    source_digest: &str,
    disk_limit: u64,
    deadline: Instant,
) -> Result<MaterializedSource, SourceMaterializationError> {
    let limits = ArchiveLimits::new(disk_limit, disk_limit, MAX_SOURCE_ARCHIVE_ENTRIES)
        .map_err(classify_materialization_error)?;
    let source_dir = job_dir.join("source");
    let materialized = source_store
        .materialize_with_tree(source_reference, source_digest, &source_dir, limits)
        .map_err(classify_materialization_error)?;
    let tree = VerifiedSourceTree::capture(&source_dir, materialized.entries, deadline).map_err(
        |error| {
            SourceMaterializationError::Internal(format!(
                "extracted source tree cannot be verified: {error}"
            ))
        },
    )?;
    Ok(MaterializedSource {
        job_dir,
        source_dir,
        extracted_bytes: materialized.receipt.extracted_bytes,
        tree: Arc::new(tree),
    })
}

fn classify_materialization_error(error: CasArchiveError) -> SourceMaterializationError {
    match error {
        CasArchiveError::DigestMismatch => SourceMaterializationError::DigestMismatch,
        CasArchiveError::ResourceLimit => SourceMaterializationError::ResourceLimit,
        CasArchiveError::InvalidReference
        | CasArchiveError::InvalidDigest
        | CasArchiveError::UnsafeArchive
        | CasArchiveError::DestinationExists => SourceMaterializationError::UnsafeArchive,
        CasArchiveError::Unavailable(message) | CasArchiveError::Io(message) => {
            SourceMaterializationError::Internal(message)
        }
    }
}

fn canonical_directory(path: PathBuf, label: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{label} must be absolute"));
    }
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| format!("{label} {} cannot be inspected: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "{label} {} must be a non-symlink directory",
            path.display()
        ));
    }
    fs::canonicalize(&path).map_err(|error| {
        format!(
            "{label} {} cannot be canonicalized: {error}",
            path.display()
        )
    })
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use rustok_build_source::SourceTreeEntry;
    use sha2::{Digest, Sha256};
    use std::{os::unix::fs::symlink, time::Duration};

    #[test]
    fn exact_source_tree_rejects_content_identity_and_path_drift() {
        let root =
            std::env::temp_dir().join(format!("rustok-source-tree-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        for mutation in [
            "bytes",
            "same-bytes",
            "extra-dir",
            "missing",
            "symlink",
            "hardlink",
            "root",
        ] {
            let path = root.join(mutation);
            fs::create_dir_all(path.join("nested")).unwrap();
            fs::write(path.join("nested/code"), b"verified").unwrap();
            fs::write(path.join("empty"), b"").unwrap();
            let expected = BTreeMap::from([
                (PathBuf::from("nested"), SourceTreeEntry::Directory),
                (
                    PathBuf::from("nested/code"),
                    SourceTreeEntry::File {
                        bytes: 8,
                        digest: format!("sha256:{}", hex::encode(Sha256::digest(b"verified"))),
                    },
                ),
                (
                    PathBuf::from("empty"),
                    SourceTreeEntry::File {
                        bytes: 0,
                        digest: format!("sha256:{}", hex::encode(Sha256::digest(b""))),
                    },
                ),
            ]);
            let deadline = Instant::now() + Duration::from_secs(5);
            let tree = VerifiedSourceTree::capture(&path, expected, deadline).unwrap();
            tree.verify(deadline).unwrap();
            match mutation {
                "bytes" => fs::write(path.join("nested/code"), b"replaced").unwrap(),
                "same-bytes" => {
                    fs::rename(path.join("nested/code"), root.join("old-code")).unwrap();
                    fs::write(path.join("nested/code"), b"verified").unwrap();
                }
                "extra-dir" => fs::create_dir(path.join("extra")).unwrap(),
                "missing" => fs::remove_file(path.join("empty")).unwrap(),
                "symlink" => {
                    fs::remove_file(path.join("empty")).unwrap();
                    symlink("nested/code", path.join("empty")).unwrap();
                }
                "hardlink" => fs::hard_link(path.join("nested/code"), root.join("alias")).unwrap(),
                "root" => {
                    fs::rename(&path, root.join("old-root")).unwrap();
                    fs::create_dir_all(path.join("nested")).unwrap();
                    fs::write(path.join("nested/code"), b"verified").unwrap();
                    fs::write(path.join("empty"), b"").unwrap();
                }
                _ => unreachable!(),
            }
            assert!(tree.verify(deadline).is_err(), "{mutation}");
            if !matches!(mutation, "same-bytes" | "root") {
                assert!(
                    VerifiedSourceTree::capture(&path, tree.expected.clone(), deadline).is_err(),
                    "{mutation}: archive-derived evidence must reject changed tree even before baseline capture"
                );
            }
        }
        fs::remove_dir_all(root).unwrap();
    }
}
