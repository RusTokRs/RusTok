use std::{
    fs,
    path::{Path, PathBuf},
};

use rustok_build_source::{ArchiveLimits, CasArchiveError, CasArchiveStore};
use rustok_modules::ModuleBuildRequest;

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
    ) -> Result<MaterializedSource, SourceMaterializationError> {
        self.materialize_in(request, workspace, false).await
    }

    /// Give the network-scoped launcher its own exact source copy and scratch
    /// directory. The final build source does not yet exist at this boundary.
    pub(crate) async fn materialize_dependency_source(
        &self,
        request: &ModuleBuildRequest,
        workspace: &AttemptWorkspace,
    ) -> Result<MaterializedSource, SourceMaterializationError> {
        self.materialize_in(request, workspace, true).await
    }

    async fn materialize_in(
        &self,
        request: &ModuleBuildRequest,
        workspace: &AttemptWorkspace,
        dependency: bool,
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
    pub(crate) job_dir: PathBuf,
    pub(crate) is_new: bool,
    pub(crate) external_started: bool,
}

impl AttemptWorkspace {
    pub(crate) fn cleanup_unstarted(&self, retain_fence: bool) -> Result<(), String> {
        if !self.is_new || self.external_started {
            return Err("cannot clean an existing or externally started build attempt".into());
        }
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

    fn existing(
        workspace_root: &Path,
        request_id: uuid::Uuid,
        attempt: u32,
    ) -> Result<Option<Self>, String> {
        let root = attempt_root(workspace_root, request_id, attempt)?;
        match fs::symlink_metadata(&root) {
            Ok(_) => {
                validate_attempt_directory(&root)?;
                Ok(Some(Self {
                    job_dir: root.join("job"),
                    root,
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
        let is_new = match create_private_directory(&root) {
            Ok(()) => {
                fs::File::open(workspace_root)
                    .and_then(|directory| directory.sync_all())
                    .map_err(|_| "could not persist module build attempt fence".to_string())?;
                create_private_directory(&job_dir)
                    .map_err(|_| "could not create module build job directory".to_string())?;
                fs::File::open(&root)
                    .and_then(|directory| directory.sync_all())
                    .map_err(|_| "could not persist module build job directory".to_string())?;
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(_) => return Err("could not reserve module build attempt directory".into()),
        };
        validate_attempt_directory(&root)?;
        Ok(Self {
            root,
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

fn validate_attempt_directory(root: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(root)
        .map_err(|_| "module build attempt fence cannot be inspected".to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("module build attempt fence is not a directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o777 != 0o700 {
            return Err("module build attempt fence must be private (0700)".into());
        }
    }
    Ok(())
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
}

fn materialize_archive(
    source_store: CasArchiveStore,
    job_dir: PathBuf,
    source_reference: &str,
    source_digest: &str,
    disk_limit: u64,
) -> Result<MaterializedSource, SourceMaterializationError> {
    let limits = ArchiveLimits::new(disk_limit, disk_limit, MAX_SOURCE_ARCHIVE_ENTRIES)
        .map_err(classify_materialization_error)?;
    let source_dir = job_dir.join("source");
    let receipt = source_store
        .materialize(source_reference, source_digest, &source_dir, limits)
        .map_err(classify_materialization_error)?;
    Ok(MaterializedSource {
        job_dir,
        source_dir,
        extracted_bytes: receipt.extracted_bytes,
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
