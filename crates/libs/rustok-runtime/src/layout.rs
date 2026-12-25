use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

pub const INSTANCE_LAYOUT_REVISION: u8 = 1;
const MAX_INSTANCE_MARKER_BYTES: u64 = 4096;

/// Host-local placement of one RusToK installation.
///
/// The path is deliberately not a release, artifact, object, or migration
/// identity. Hosts bind it before preflight; durable platform identity remains
/// in PostgreSQL and content-addressed receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstancePlacement {
    pub instance_id: Uuid,
    pub root: String,
}

impl InstancePlacement {
    pub fn new(root: impl Into<String>) -> Self {
        Self {
            instance_id: Uuid::new_v4(),
            root: root.into(),
        }
    }

    pub fn validate(&self) -> Result<(), InstanceLayoutError> {
        if self.instance_id.is_nil() {
            return Err(InstanceLayoutError::InvalidRoot(
                "instance ID must not be nil".to_owned(),
            ));
        }
        if self.root.trim().is_empty() {
            return Err(InstanceLayoutError::InvalidRoot(
                "instance root is required".to_string(),
            ));
        }
        if self.root.contains('\0') {
            return Err(InstanceLayoutError::InvalidRoot(
                "instance root contains a NUL character".to_string(),
            ));
        }
        Ok(())
    }
}

/// Deterministic portable layout rooted at an operator-selected directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceLayout {
    placement: InstancePlacement,
    root: PathBuf,
}

impl InstanceLayout {
    pub fn resolve(
        placement: InstancePlacement,
        invocation_dir: impl AsRef<Path>,
    ) -> Result<Self, InstanceLayoutError> {
        placement.validate()?;
        let root = PathBuf::from(placement.root.trim());
        let absolute = if root.is_absolute() {
            root
        } else {
            invocation_dir.as_ref().join(root)
        };
        let root = canonicalize_existing_prefix(&normalize_absolute_path(&absolute)?)?;
        Ok(Self {
            placement: InstancePlacement {
                instance_id: placement.instance_id,
                root: root.to_string_lossy().into_owned(),
            },
            root,
        })
    }

    pub fn placement(&self) -> &InstancePlacement {
        &self.placement
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn resolve_relative(
        &self,
        relative: impl AsRef<Path>,
    ) -> Result<PathBuf, InstanceLayoutError> {
        let relative = relative.as_ref();
        if relative.is_absolute()
            || relative
                .as_os_str()
                .to_str()
                .is_some_and(|text| text.contains('\0'))
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::RootDir | Component::ParentDir | Component::Prefix(_)
                )
            })
        {
            return Err(InstanceLayoutError::InvalidRelativePath {
                path: relative.display().to_string(),
            });
        }
        Ok(self.root.join(relative))
    }

    pub fn marker(&self) -> PathBuf {
        self.state().join("instance.json")
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config")
    }

    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub fn operations(&self) -> PathBuf {
        self.root.join("operations")
    }

    pub fn operations_releases(&self) -> PathBuf {
        self.operations().join("releases/sha256")
    }

    pub fn operations_release(
        &self,
        digest: &str,
        target: &str,
    ) -> Result<PathBuf, InstanceLayoutError> {
        Ok(self
            .operations_releases()
            .join(sha256_hex(digest)?)
            .join(path_segment("operations target", target)?))
    }

    pub fn releases(&self) -> PathBuf {
        self.root.join("releases")
    }

    pub fn platform_releases(&self) -> PathBuf {
        self.releases().join("platform/sha256")
    }

    pub fn platform_bundle(&self, digest: &str) -> Result<PathBuf, InstanceLayoutError> {
        Ok(self.platform_releases().join(sha256_hex(digest)?))
    }

    pub fn platform_role(
        &self,
        bundle_digest: &str,
        role: &str,
    ) -> Result<PathBuf, InstanceLayoutError> {
        Ok(self
            .platform_bundle(bundle_digest)?
            .join(path_segment("platform role", role)?))
    }

    pub fn sources(&self) -> PathBuf {
        self.root.join("sources")
    }

    pub fn source_objects(&self) -> PathBuf {
        self.sources().join("objects")
    }

    pub fn source_object(&self, digest: &str) -> Result<PathBuf, InstanceLayoutError> {
        sharded_digest_path(&self.source_objects(), digest)
    }

    pub fn source_receipts(&self) -> PathBuf {
        self.sources().join("receipts")
    }

    pub fn source_receipt(&self, digest: &str) -> Result<PathBuf, InstanceLayoutError> {
        sharded_digest_path(&self.source_receipts(), digest)
    }

    pub fn storage(&self) -> PathBuf {
        self.root.join("storage")
    }

    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn service_data(&self) -> PathBuf {
        self.data().join("services")
    }

    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    pub fn deployment_slots(&self) -> PathBuf {
        self.state().join("deployment/slots")
    }

    /// Durable, role-scoped agent slot record. The slot contains only the
    /// exact assignment receipt; executable bytes live in the immutable
    /// release materialization addressed by the bundle digest.
    pub fn deployment_slot(&self, role: &str, slot: &str) -> Result<PathBuf, InstanceLayoutError> {
        Ok(self
            .deployment_slots()
            .join(path_segment("deployment role", role)?)
            .join(format!("{}.json", path_segment("deployment slot", slot)?)))
    }

    pub fn deployment_journal(&self) -> PathBuf {
        self.state().join("deployment/journal")
    }

    /// Restart-safe local journal for one owner operation. It is evidence only:
    /// PostgreSQL desired/observed state remains the release authority.
    pub fn deployment_operation_journal(
        &self,
        operation_id: &str,
    ) -> Result<PathBuf, InstanceLayoutError> {
        Ok(self
            .deployment_journal()
            .join(path_segment("deployment operation", operation_id)?))
    }

    pub fn operations_slots(&self) -> PathBuf {
        self.state().join("operations/slots")
    }

    pub fn operations_journal(&self) -> PathBuf {
        self.state().join("operations/journal")
    }

    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    pub fn static_distribution_work(&self) -> PathBuf {
        self.work().join("static-distribution")
    }

    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn deployment_cache(&self) -> PathBuf {
        self.cache().join("deployment")
    }

    pub fn deployment_cache_entry(&self, digest: &str) -> Result<PathBuf, InstanceLayoutError> {
        sharded_digest_path(&self.deployment_cache(), digest)
    }

    pub fn module_runtime_cache(&self) -> PathBuf {
        self.cache().join("module-runtime")
    }

    pub fn module_payload_cache_entry(&self, digest: &str) -> Result<PathBuf, InstanceLayoutError> {
        sharded_digest_path(&self.module_runtime_cache().join("payload"), digest)
    }

    pub fn prepared_module_cache_entry(
        &self,
        runtime_fingerprint: &str,
        payload_digest: &str,
    ) -> Result<PathBuf, InstanceLayoutError> {
        Ok(self
            .module_runtime_cache()
            .join("prepared")
            .join(sha256_hex(runtime_fingerprint)?)
            .join(sha256_hex(payload_digest)?))
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn run(&self) -> PathBuf {
        self.root.join("run")
    }

    fn managed_directories(&self) -> Vec<PathBuf> {
        [
            self.bin(),
            self.config(),
            self.operations_releases(),
            self.platform_releases(),
            self.source_objects(),
            self.source_receipts(),
            self.storage(),
            self.service_data(),
            self.deployment_slots(),
            self.deployment_journal(),
            self.operations_slots(),
            self.operations_journal(),
            self.static_distribution_work(),
            self.deployment_cache(),
            self.module_runtime_cache(),
            self.logs(),
            self.run(),
        ]
        .into_iter()
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceLayoutMarker {
    pub layout_revision: u8,
    pub instance_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceLayoutPreparation {
    pub root: String,
    pub marker: String,
    pub created: bool,
    pub resumed: bool,
}

#[derive(Debug, Error)]
pub enum InstanceLayoutError {
    #[error("invalid instance root: {0}")]
    InvalidRoot(String),
    #[error("invalid instance-relative path `{path}`")]
    InvalidRelativePath { path: String },
    #[error("invalid canonical SHA-256 digest `{value}`")]
    InvalidDigest { value: String },
    #[error("invalid {name} path segment `{value}`")]
    InvalidPathSegment { name: &'static str, value: String },
    #[error("managed instance path `{path}` must not be a symbolic link or junction")]
    UnsafeManagedLink { path: String },
    #[error("instance root `{root}` is not empty and has no matching RusToK marker")]
    UnownedRoot { root: String },
    #[error("instance root `{root}` overlaps an existing RusToK instance at `{owner_root}`")]
    OverlappingRoot { root: String, owner_root: String },
    #[error("instance root marker does not match instance {expected}")]
    MarkerMismatch { expected: Uuid },
    #[error("unsupported instance layout revision `{0}`")]
    UnsupportedRevision(u8),
    #[error("instance layout I/O failed for `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid instance layout marker `{path}`: {source}")]
    InvalidMarker {
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

fn sha256_hex(value: &str) -> Result<&str, InstanceLayoutError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(InstanceLayoutError::InvalidDigest {
            value: value.to_string(),
        });
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(InstanceLayoutError::InvalidDigest {
            value: value.to_string(),
        });
    }
    Ok(hex)
}

fn sharded_digest_path(root: &Path, digest: &str) -> Result<PathBuf, InstanceLayoutError> {
    let hex = sha256_hex(digest)?;
    Ok(root
        .join("sha256")
        .join(&hex[..2])
        .join(&hex[2..4])
        .join(hex))
}

fn path_segment<'a>(name: &'static str, value: &'a str) -> Result<&'a str, InstanceLayoutError> {
    if value.is_empty()
        || value.len() > 128
        || value == "."
        || value == ".."
        || !value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
        })
    {
        return Err(InstanceLayoutError::InvalidPathSegment {
            name,
            value: value.to_string(),
        });
    }
    Ok(value)
}

fn normalize_absolute_path(path: &Path) -> Result<PathBuf, InstanceLayoutError> {
    if !path.is_absolute() {
        return Err(InstanceLayoutError::InvalidRoot(format!(
            "resolved instance root `{}` is not absolute",
            path.display()
        )));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(InstanceLayoutError::InvalidRoot(format!(
                        "instance root `{}` escapes its filesystem root",
                        path.display()
                    )));
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

fn canonicalize_existing_prefix(path: &Path) -> Result<PathBuf, InstanceLayoutError> {
    let mut existing = path;
    let mut missing = Vec::new();
    while !existing.exists() {
        let name = existing.file_name().ok_or_else(|| {
            InstanceLayoutError::InvalidRoot(format!(
                "instance root `{}` has no existing filesystem prefix",
                path.display()
            ))
        })?;
        missing.push(name.to_os_string());
        existing = existing.parent().ok_or_else(|| {
            InstanceLayoutError::InvalidRoot(format!(
                "instance root `{}` has no existing filesystem prefix",
                path.display()
            ))
        })?;
    }
    let mut canonical = portable_canonical_path(
        std::fs::canonicalize(existing).map_err(|source| io_error(existing, source))?,
    );
    for component in missing.into_iter().rev() {
        canonical.push(component);
    }
    normalize_absolute_path(&canonical)
}

fn portable_canonical_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let rendered = path.to_string_lossy();
        if let Some(rest) = rendered.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = rendered.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn pending_marker_path(root: &Path, instance_id: Uuid) -> PathBuf {
    root.join(format!(".rustok-instance.{instance_id}.pending"))
}

fn pending_markers(root: &Path) -> Result<Vec<PathBuf>, InstanceLayoutError> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error(root, source)),
    };
    let mut pending = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| io_error(root, source))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".rustok-instance.") && name.ends_with(".pending") {
            pending.push(entry.path());
            if pending.len() == 2 {
                break;
            }
        }
    }
    Ok(pending)
}

/// A partially prepared ancestor reserves its instance root just as a
/// completed marker does. Do not create nested installations underneath it.
fn reject_overlapping_root(layout: &InstanceLayout) -> Result<(), InstanceLayoutError> {
    for ancestor in layout.root().ancestors().skip(1) {
        let marker = ancestor.join("state/instance.json");
        let committed = match std::fs::symlink_metadata(&marker) {
            Ok(_) => true,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                false
            }
            Err(source) => return Err(io_error(&marker, source)),
        };
        if committed || !pending_markers(ancestor)?.is_empty() {
            return Err(InstanceLayoutError::OverlappingRoot {
                root: layout.root().display().to_string(),
                owner_root: ancestor.display().to_string(),
            });
        }
    }
    Ok(())
}

enum ObservedMarker {
    Committed(InstanceLayoutMarker),
    Pending {
        marker: InstanceLayoutMarker,
        path: PathBuf,
    },
}

/// Marker ownership is observed without following managed links or changing
/// the namespace. A simultaneous final and pending witness is ambiguous;
/// neither may silently supersede the other.
fn observe_instance_marker(
    layout: &InstanceLayout,
) -> Result<Option<ObservedMarker>, InstanceLayoutError> {
    let root = layout.root();
    let marker_path = layout.marker();
    reject_managed_links(root, &marker_path)?;
    let committed = marker_metadata(root, &marker_path)?.is_some();
    let mut pending = pending_markers(root)?.into_iter();
    let pending_path = pending.next();
    if pending.next().is_some() || (committed && pending_path.is_some()) {
        return Err(InstanceLayoutError::InvalidRoot(format!(
            "instance root `{}` contains ambiguous instance markers",
            root.display()
        )));
    }
    if committed {
        return Ok(Some(ObservedMarker::Committed(read_marker_file(
            root,
            &marker_path,
        )?)));
    }
    let Some(path) = pending_path else {
        return Ok(None);
    };
    let marker = read_marker_file(root, &path)?;
    if path != pending_marker_path(root, marker.instance_id) {
        return Err(InstanceLayoutError::InvalidRoot(
            "pending instance marker filename does not match its instance ID".into(),
        ));
    }
    Ok(Some(ObservedMarker::Pending { marker, path }))
}

pub fn bind_instance_placement(
    root: impl Into<String>,
    invocation_dir: impl AsRef<Path>,
) -> Result<InstancePlacement, InstanceLayoutError> {
    let provisional = InstancePlacement::new(root);
    let layout = InstanceLayout::resolve(provisional, invocation_dir)?;
    reject_overlapping_root(&layout)?;
    validate_layout_root(&layout)?;
    if let Some(observed) = observe_instance_marker(&layout)? {
        validate_managed_directories(&layout)?;
        let marker = match observed {
            ObservedMarker::Committed(marker) | ObservedMarker::Pending { marker, .. } => marker,
        };
        return Ok(InstancePlacement {
            instance_id: marker.instance_id,
            root: layout.root().display().to_string(),
        });
    }
    if layout.root().exists() && directory_has_entries(layout.root())? {
        return Err(InstanceLayoutError::UnownedRoot {
            root: layout.root().display().to_string(),
        });
    }
    Ok(layout.placement().clone())
}

/// Opens a layout for read/path resolution without claiming an unowned root.
///
/// A prepared instance reuses its durable marker identity. An unprepared root
/// (including a pending marker) receives an invocation-local identity that must
/// never be persisted; only bind/prepare may resume a pending claim.
pub fn inspect_instance_layout(
    root: impl Into<String>,
    invocation_dir: impl AsRef<Path>,
) -> Result<InstanceLayout, InstanceLayoutError> {
    let provisional = InstancePlacement::new(root);
    let layout = InstanceLayout::resolve(provisional, invocation_dir)?;
    reject_overlapping_root(&layout)?;
    validate_layout_root(&layout)?;
    let Some(ObservedMarker::Committed(marker)) = observe_instance_marker(&layout)? else {
        return Ok(layout);
    };
    validate_managed_directories(&layout)?;
    InstanceLayout::resolve(
        InstancePlacement {
            instance_id: marker.instance_id,
            root: layout.root().display().to_string(),
        },
        layout.root(),
    )
}

fn validate_layout_root(layout: &InstanceLayout) -> Result<(), InstanceLayoutError> {
    reject_managed_links(layout.root(), layout.root())?;
    if layout.root().exists() && !layout.root().is_dir() {
        return Err(InstanceLayoutError::InvalidRoot(format!(
            "`{}` is not a directory",
            layout.root().display()
        )));
    }
    Ok(())
}

/// Before any creation or marker promotion, check every known managed path.
/// An already existing foreign file or link is not an installer-owned
/// directory and is never removed to make preparation succeed.
fn validate_managed_directories(layout: &InstanceLayout) -> Result<(), InstanceLayoutError> {
    for path in layout.managed_directories() {
        reject_managed_links(layout.root(), &path)?;
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_dir() => {
                return Err(InstanceLayoutError::InvalidRoot(format!(
                    "managed instance directory `{}` is not a directory",
                    path.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(path, source)),
        }
    }
    Ok(())
}

/// Promote only the exact pending witness. Recheck managed path links and
/// the marker namespace immediately before publishing; this is not a proof
/// of containment against an external process concurrently replacing paths.
fn publish_pending_marker(
    layout: &InstanceLayout,
    pending: &Path,
) -> Result<(), InstanceLayoutError> {
    validate_managed_directories(layout)?;
    reject_managed_links(layout.root(), &layout.marker())?;
    std::fs::create_dir_all(layout.state()).map_err(|source| io_error(layout.state(), source))?;
    match observe_instance_marker(layout)? {
        Some(ObservedMarker::Pending { marker, path }) if path == pending => {
            validate_marker(layout, &marker)?;
            reject_managed_links(layout.root(), pending)?;
            reject_managed_links(layout.root(), &layout.marker())?;
            std::fs::rename(pending, layout.marker())
                .map_err(|source| io_error(layout.marker(), source))?;
            Ok(())
        }
        _ => Err(InstanceLayoutError::InvalidRoot(
            "instance marker namespace changed before pending publication".into(),
        )),
    }
}

pub fn prepare_instance_layout(
    layout: &InstanceLayout,
) -> Result<InstanceLayoutPreparation, InstanceLayoutError> {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    reject_overlapping_root(layout)?;
    validate_layout_root(layout)?;
    let root_existed = layout.root().exists();
    let observed = observe_instance_marker(layout)?;

    if let Some(observed) = observed {
        validate_managed_directories(layout)?;
        match observed {
            ObservedMarker::Committed(marker) => validate_marker(layout, &marker)?,
            ObservedMarker::Pending { marker, path } => {
                validate_marker(layout, &marker)?;
                publish_pending_marker(layout, &path)?;
            }
        }
        create_managed_directories(layout)?;
        return Ok(preparation(layout, false, true));
    }

    if root_existed && directory_has_entries(layout.root())? {
        return Err(InstanceLayoutError::UnownedRoot {
            root: layout.root().display().to_string(),
        });
    }

    validate_managed_directories(layout)?;
    fs::create_dir_all(layout.root()).map_err(|source| io_error(layout.root(), source))?;
    let pending = pending_marker_path(layout.root(), layout.placement().instance_id);
    reject_managed_links(layout.root(), &pending)?;
    let marker = InstanceLayoutMarker {
        layout_revision: INSTANCE_LAYOUT_REVISION,
        instance_id: layout.placement().instance_id,
    };
    let bytes = serde_json::to_vec_pretty(&marker).map_err(|source| {
        InstanceLayoutError::InvalidMarker {
            path: pending.display().to_string(),
            source,
        }
    })?;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pending)
    {
        Ok(mut file) => {
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|source| io_error(&pending, source))?;
        }
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = read_marker_file(layout.root(), &pending)?;
            validate_marker(layout, &existing)?;
        }
        Err(source) => return Err(io_error(&pending, source)),
    }
    publish_pending_marker(layout, &pending)?;
    create_managed_directories(layout)?;
    Ok(preparation(layout, !root_existed, false))
}

fn marker_metadata(
    root: &Path,
    path: &Path,
) -> Result<Option<std::fs::Metadata>, InstanceLayoutError> {
    reject_managed_links(root, path)?;
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_INSTANCE_MARKER_BYTES => {
            Ok(Some(metadata))
        }
        Ok(_) => Err(invalid_marker_file(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(io_error(path, source)),
    }
}

fn invalid_marker_file(path: &Path) -> InstanceLayoutError {
    InstanceLayoutError::InvalidRoot(format!(
        "instance marker `{}` must be a bounded regular file",
        path.display()
    ))
}

fn read_marker_file(root: &Path, path: &Path) -> Result<InstanceLayoutMarker, InstanceLayoutError> {
    use std::io::Read;
    marker_metadata(root, path)?.ok_or_else(|| invalid_marker_file(path))?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Reject a swapped leaf link and avoid blocking on a replaced FIFO.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options
        .open(path)
        .map_err(|source| io_error(path, source))?;
    let metadata = file.metadata().map_err(|source| io_error(path, source))?;
    if is_managed_link(&metadata)
        || !metadata.is_file()
        || metadata.len() > MAX_INSTANCE_MARKER_BYTES
    {
        return Err(invalid_marker_file(path));
    }
    let mut bytes = Vec::new();
    file.take(MAX_INSTANCE_MARKER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io_error(path, source))?;
    if bytes.len() as u64 > MAX_INSTANCE_MARKER_BYTES {
        return Err(invalid_marker_file(path));
    }
    let marker: InstanceLayoutMarker =
        serde_json::from_slice(&bytes).map_err(|source| InstanceLayoutError::InvalidMarker {
            path: path.display().to_string(),
            source,
        })?;
    if marker.layout_revision != INSTANCE_LAYOUT_REVISION {
        return Err(InstanceLayoutError::UnsupportedRevision(
            marker.layout_revision,
        ));
    }
    if marker.instance_id.is_nil() {
        return Err(InstanceLayoutError::InvalidRoot(
            "instance marker ID must not be nil".into(),
        ));
    }
    Ok(marker)
}

fn validate_marker(
    layout: &InstanceLayout,
    marker: &InstanceLayoutMarker,
) -> Result<(), InstanceLayoutError> {
    if marker.layout_revision != INSTANCE_LAYOUT_REVISION {
        return Err(InstanceLayoutError::UnsupportedRevision(
            marker.layout_revision,
        ));
    }
    if marker.instance_id != layout.placement().instance_id {
        return Err(InstanceLayoutError::MarkerMismatch {
            expected: layout.placement().instance_id,
        });
    }
    Ok(())
}

fn directory_has_entries(path: &Path) -> Result<bool, InstanceLayoutError> {
    std::fs::read_dir(path)
        .map_err(|source| io_error(path, source))?
        .next()
        .transpose()
        .map(|entry| entry.is_some())
        .map_err(|source| io_error(path, source))
}

fn create_managed_directories(layout: &InstanceLayout) -> Result<(), InstanceLayoutError> {
    for path in layout.managed_directories() {
        reject_managed_links(layout.root(), &path)?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        if path == layout.storage() {
            use std::os::unix::fs::DirBuilderExt;
            // Match the local storage backend's creation policy regardless
            // of the installer's umask. Never chmod a pre-existing root.
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .map_err(|source| io_error(path, source))?;
    }
    Ok(())
}

pub(crate) fn reject_managed_links(root: &Path, path: &Path) -> Result<(), InstanceLayoutError> {
    let relative =
        path.strip_prefix(root)
            .map_err(|_| InstanceLayoutError::InvalidRelativePath {
                path: path.display().to_string(),
            })?;
    match std::fs::symlink_metadata(root) {
        Ok(metadata) if is_managed_link(&metadata) => {
            return Err(InstanceLayoutError::UnsafeManagedLink {
                path: root.display().to_string(),
            });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(root, source)),
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if is_managed_link(&metadata) => {
                return Err(InstanceLayoutError::UnsafeManagedLink {
                    path: current.display().to_string(),
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(source) => return Err(io_error(&current, source)),
        }
    }
    Ok(())
}

fn is_managed_link(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        // Directory junctions are reparse points but are not guaranteed to be
        // reported as symbolic links by every Windows filesystem/provider.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

fn preparation(layout: &InstanceLayout, created: bool, resumed: bool) -> InstanceLayoutPreparation {
    InstanceLayoutPreparation {
        root: layout.root().display().to_string(),
        marker: layout.marker().display().to_string(),
        created,
        resumed,
    }
}

fn io_error(path: impl AsRef<Path>, source: std::io::Error) -> InstanceLayoutError {
    InstanceLayoutError::Io {
        path: path.as_ref().display().to_string(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InstanceLayout, InstanceLayoutError, InstancePlacement, bind_instance_placement,
        prepare_instance_layout,
    };

    #[cfg(unix)]
    #[test]
    fn preparation_creates_private_storage_without_chmod_on_resume() {
        use std::{fs, os::unix::fs::PermissionsExt};

        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let layout = InstanceLayout::resolve(InstancePlacement::new("instance"), &parent).unwrap();
        prepare_instance_layout(&layout).unwrap();
        assert_eq!(
            fs::metadata(layout.storage()).unwrap().permissions().mode() & 0o077,
            0
        );
        fs::set_permissions(layout.storage(), fs::Permissions::from_mode(0o750)).unwrap();
        prepare_instance_layout(&layout).unwrap();
        assert_eq!(
            fs::metadata(layout.storage()).unwrap().permissions().mode() & 0o777,
            0o750
        );
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn relative_root_resolves_against_the_invocation_directory() {
        let base = std::env::temp_dir().join("rustok-layout-base");
        let layout = InstanceLayout::resolve(InstancePlacement::new("shop-a"), &base).unwrap();
        assert_eq!(layout.root(), base.join("shop-a"));
        assert_eq!(layout.storage(), base.join("shop-a/storage"));
        assert_eq!(layout.sources(), base.join("shop-a/sources"));
    }

    #[test]
    fn content_addressed_paths_are_portable_and_cannot_escape_the_root() {
        let base = std::env::temp_dir().join("rustok-layout-base");
        let layout = InstanceLayout::resolve(InstancePlacement::new("shop-a"), &base).unwrap();
        let digest = format!("sha256:{}", "ab".repeat(32));

        assert_eq!(
            layout.platform_role(&digest, "admin_ssr").unwrap(),
            base.join(format!(
                "shop-a/releases/platform/sha256/{}/admin_ssr",
                "ab".repeat(32)
            ))
        );
        assert_eq!(
            layout.source_object(&digest).unwrap(),
            base.join(format!(
                "shop-a/sources/objects/sha256/ab/ab/{}",
                "ab".repeat(32)
            ))
        );
        assert_eq!(
            layout.deployment_slot("api", "blue").unwrap(),
            base.join("shop-a/state/deployment/slots/api/blue.json")
        );
        assert_eq!(
            layout
                .deployment_operation_journal("operation-123")
                .unwrap(),
            base.join("shop-a/state/deployment/journal/operation-123")
        );
        assert!(layout.platform_role(&digest, "../foreign").is_err());
        assert!(layout.deployment_slot("api", "../foreign").is_err());
        // Bare dot segments pass the character allowlist but `Path::join`
        // would treat them as traversal, so they must be rejected explicitly.
        assert!(layout.platform_role(&digest, "..").is_err());
        assert!(layout.platform_role(&digest, ".").is_err());
        assert!(layout.deployment_slot("..", "blue").is_err());
        assert!(layout.deployment_operation_journal("..").is_err());
        assert!(layout.operations_release(&digest, "..").is_err());
        assert!(layout.source_object(&"AB".repeat(32)).is_err());
    }

    #[test]
    fn inspection_reuses_a_marker_but_does_not_claim_an_unprepared_root() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let unprepared_root = parent.join("unprepared");
        std::fs::create_dir_all(&unprepared_root).unwrap();
        std::fs::write(unprepared_root.join("developer.txt"), "keep").unwrap();

        let first =
            super::inspect_instance_layout(unprepared_root.display().to_string(), &parent).unwrap();
        assert!(!first.marker().exists());
        assert_eq!(
            std::fs::read_to_string(unprepared_root.join("developer.txt")).unwrap(),
            "keep"
        );

        let prepared_root = parent.join("prepared");
        let prepared = InstanceLayout::resolve(
            InstancePlacement::new(prepared_root.display().to_string()),
            &parent,
        )
        .unwrap();
        prepare_instance_layout(&prepared).unwrap();
        let inspected =
            super::inspect_instance_layout(prepared_root.display().to_string(), &parent).unwrap();
        assert_eq!(
            inspected.placement().instance_id,
            prepared.placement().instance_id
        );

        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn existing_parent_is_canonicalized_before_a_new_root_is_bound() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&parent).unwrap();
        let input = parent.join("missing").join("..").join("shop-a");
        let layout =
            InstanceLayout::resolve(InstancePlacement::new(input.display().to_string()), &parent)
                .unwrap();
        let canonical_parent =
            super::portable_canonical_path(std::fs::canonicalize(&parent).unwrap());

        assert_eq!(layout.root(), canonical_parent.join("shop-a"));
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn preparation_is_restart_safe_and_rejects_a_foreign_root() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let owned_root = parent.join("owned");
        let placement = InstancePlacement::new(owned_root.display().to_string());
        let layout = InstanceLayout::resolve(placement.clone(), &parent).unwrap();

        let first = prepare_instance_layout(&layout).unwrap();
        assert!(first.created);
        assert!(!first.resumed);
        assert!(layout.marker().is_file());
        assert!(layout.static_distribution_work().is_dir());

        let resumed = prepare_instance_layout(&layout).unwrap();
        assert!(!resumed.created);
        assert!(resumed.resumed);

        let other = InstanceLayout::resolve(
            InstancePlacement::new(owned_root.display().to_string()),
            &parent,
        )
        .unwrap();
        assert!(matches!(
            prepare_instance_layout(&other),
            Err(InstanceLayoutError::MarkerMismatch { .. })
        ));

        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn preparation_never_claims_a_nonempty_unmarked_directory() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let root = parent.join("foreign");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("keep.txt"), "user data").unwrap();
        let layout =
            InstanceLayout::resolve(InstancePlacement::new(root.display().to_string()), &parent)
                .unwrap();

        assert!(matches!(
            prepare_instance_layout(&layout),
            Err(InstanceLayoutError::UnownedRoot { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(root.join("keep.txt")).unwrap(),
            "user data"
        );

        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn binding_rejects_a_root_nested_inside_an_existing_instance() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let owner = InstanceLayout::resolve(
            InstancePlacement::new(parent.join("owner").display().to_string()),
            &parent,
        )
        .unwrap();
        prepare_instance_layout(&owner).unwrap();

        assert!(matches!(
            bind_instance_placement(owner.root().join("nested").display().to_string(), &parent),
            Err(InstanceLayoutError::OverlappingRoot { .. })
        ));

        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn binding_resumes_an_exact_pending_marker_after_process_loss() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let root = parent.join("pending");
        std::fs::create_dir_all(&root).unwrap();
        let instance_id = uuid::Uuid::new_v4();
        let pending = root.join(format!(".rustok-instance.{instance_id}.pending"));
        std::fs::write(
            &pending,
            serde_json::to_vec(&super::InstanceLayoutMarker {
                layout_revision: super::INSTANCE_LAYOUT_REVISION,
                instance_id,
            })
            .unwrap(),
        )
        .unwrap();

        let placement =
            bind_instance_placement(root.display().to_string(), &parent).expect("resume binding");
        assert_eq!(placement.instance_id, instance_id);
        let layout = InstanceLayout::resolve(placement, &parent).unwrap();
        let resumed = prepare_instance_layout(&layout).unwrap();
        assert!(resumed.resumed);
        assert!(layout.marker().is_file());
        assert!(!pending.exists());

        std::fs::remove_dir_all(parent).unwrap();
    }

    fn write_pending_fixture(
        root: &std::path::Path,
        filename_id: uuid::Uuid,
        marker_id: uuid::Uuid,
    ) -> std::path::PathBuf {
        std::fs::create_dir_all(root).unwrap();
        let pending = super::pending_marker_path(root, filename_id);
        std::fs::write(
            &pending,
            serde_json::to_vec(&super::InstanceLayoutMarker {
                layout_revision: super::INSTANCE_LAYOUT_REVISION,
                instance_id: marker_id,
            })
            .unwrap(),
        )
        .unwrap();
        pending
    }

    #[test]
    fn pending_marker_requires_exact_nonnil_identity_and_bounded_regular_file() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let root = parent.join("wrong-marker");
        let id = uuid::Uuid::new_v4();
        let pending = write_pending_fixture(&root, id, uuid::Uuid::new_v4());
        let before = std::fs::read(&pending).unwrap();
        assert!(bind_instance_placement(root.display().to_string(), &parent).is_err());
        let layout = InstanceLayout::resolve(
            InstancePlacement {
                instance_id: id,
                root: root.display().to_string(),
            },
            &parent,
        )
        .unwrap();
        assert!(prepare_instance_layout(&layout).is_err());
        assert_eq!(std::fs::read(&pending).unwrap(), before);
        assert!(!layout.marker().exists());

        let nil_root = parent.join("nil-marker");
        write_pending_fixture(&nil_root, uuid::Uuid::nil(), uuid::Uuid::nil());
        assert!(bind_instance_placement(nil_root.display().to_string(), &parent).is_err());
        assert!(
            InstanceLayout::resolve(
                InstancePlacement {
                    instance_id: uuid::Uuid::nil(),
                    root: nil_root.display().to_string()
                },
                &parent,
            )
            .is_err()
        );

        let oversized_root = parent.join("oversized");
        std::fs::create_dir_all(&oversized_root).unwrap();
        let oversized = super::pending_marker_path(&oversized_root, id);
        std::fs::write(
            &oversized,
            vec![b' '; super::MAX_INSTANCE_MARKER_BYTES as usize + 1],
        )
        .unwrap();
        assert!(matches!(
            bind_instance_placement(oversized_root.display().to_string(), &parent),
            Err(InstanceLayoutError::InvalidRoot(_))
        ));
        assert_eq!(
            std::fs::metadata(oversized).unwrap().len(),
            super::MAX_INSTANCE_MARKER_BYTES + 1
        );
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn direct_prepare_refuses_nested_pending_owner_and_ambiguous_markers() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let root = parent.join("owner");
        let id = uuid::Uuid::new_v4();
        let pending = write_pending_fixture(&root, id, id);
        let nested = InstanceLayout::resolve(
            InstancePlacement::new(root.join("nested").display().to_string()),
            &parent,
        )
        .unwrap();
        assert!(matches!(
            bind_instance_placement(nested.root().display().to_string(), &parent),
            Err(InstanceLayoutError::OverlappingRoot { .. })
        ));
        assert!(matches!(
            prepare_instance_layout(&nested),
            Err(InstanceLayoutError::OverlappingRoot { .. })
        ));
        assert!(!nested.root().exists());
        assert!(pending.is_file());

        let owned = InstanceLayout::resolve(
            InstancePlacement {
                instance_id: id,
                root: root.display().to_string(),
            },
            &parent,
        )
        .unwrap();
        prepare_instance_layout(&owned).unwrap();
        let original = std::fs::read(owned.marker()).unwrap();
        let conflicting = write_pending_fixture(&root, uuid::Uuid::new_v4(), id);
        assert!(bind_instance_placement(root.display().to_string(), &parent).is_err());
        assert!(prepare_instance_layout(&owned).is_err());
        assert_eq!(std::fs::read(owned.marker()).unwrap(), original);
        assert!(conflicting.is_file());

        let direct_nested = InstanceLayout::resolve(
            InstancePlacement::new(root.join("another").display().to_string()),
            &parent,
        )
        .unwrap();
        assert!(matches!(
            prepare_instance_layout(&direct_nested),
            Err(InstanceLayoutError::OverlappingRoot { .. })
        ));
        assert!(!direct_nested.root().exists());
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn pending_recovery_never_promotes_through_a_managed_directory_link() {
        use std::os::unix::fs::symlink;
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let root = parent.join("owned");
        let outside = parent.join("outside");
        let id = uuid::Uuid::new_v4();
        let pending = write_pending_fixture(&root, id, id);
        let before = std::fs::read(&pending).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "unrelated").unwrap();
        symlink(&outside, root.join("state")).unwrap();
        let layout = InstanceLayout::resolve(
            InstancePlacement {
                instance_id: id,
                root: root.display().to_string(),
            },
            &parent,
        )
        .unwrap();
        assert!(matches!(
            bind_instance_placement(root.display().to_string(), &parent),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        assert!(matches!(
            super::inspect_instance_layout(root.display().to_string(), &parent),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        assert!(matches!(
            prepare_instance_layout(&layout),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        assert!(!outside.join("instance.json").exists());
        assert_eq!(std::fs::read(&pending).unwrap(), before);
        assert_eq!(
            std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "unrelated"
        );
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn completed_marker_pending_marker_and_replaced_root_links_are_refused() {
        use std::os::unix::fs::symlink;
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let outside = parent.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let id = uuid::Uuid::new_v4();
        let source = outside.join("fixture.json");
        std::fs::write(
            &source,
            serde_json::to_vec(&super::InstanceLayoutMarker {
                layout_revision: super::INSTANCE_LAYOUT_REVISION,
                instance_id: id,
            })
            .unwrap(),
        )
        .unwrap();
        let completed = parent.join("completed");
        std::fs::create_dir_all(completed.join("state")).unwrap();
        symlink(&source, completed.join("state/instance.json")).unwrap();
        assert!(matches!(
            bind_instance_placement(completed.display().to_string(), &parent),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        assert!(matches!(
            super::inspect_instance_layout(completed.display().to_string(), &parent),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        let pending_root = parent.join("pending");
        std::fs::create_dir_all(&pending_root).unwrap();
        let pending = super::pending_marker_path(&pending_root, id);
        symlink(&source, &pending).unwrap();
        let pending_layout = InstanceLayout::resolve(
            InstancePlacement {
                instance_id: id,
                root: pending_root.display().to_string(),
            },
            &parent,
        )
        .unwrap();
        assert!(matches!(
            prepare_instance_layout(&pending_layout),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        assert!(!pending_layout.marker().exists());

        let root = parent.join("replaced");
        let layout =
            InstanceLayout::resolve(InstancePlacement::new(root.display().to_string()), &parent)
                .unwrap();
        symlink(&outside, &root).unwrap();
        assert!(matches!(
            prepare_instance_layout(&layout),
            Err(InstanceLayoutError::UnsafeManagedLink { .. })
        ));
        assert!(!outside.join("state").exists());
        assert!(source.is_file());
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn independent_roots_support_multiple_instances_on_one_host() {
        let parent = std::env::temp_dir().join(format!("rustok-layout-{}", uuid::Uuid::new_v4()));
        let first = InstanceLayout::resolve(
            InstancePlacement::new(parent.join("shop-a").display().to_string()),
            &parent,
        )
        .unwrap();
        let second = InstanceLayout::resolve(
            InstancePlacement::new(parent.join("shop-b").display().to_string()),
            &parent,
        )
        .unwrap();

        prepare_instance_layout(&first).unwrap();
        prepare_instance_layout(&second).unwrap();

        assert_ne!(
            first.placement().instance_id,
            second.placement().instance_id
        );
        assert_ne!(first.root(), second.root());
        assert!(first.platform_releases().is_dir());
        assert!(second.platform_releases().is_dir());
        assert!(first.module_runtime_cache().is_dir());
        assert!(second.module_runtime_cache().is_dir());

        std::fs::remove_dir_all(parent).unwrap();
    }
}
