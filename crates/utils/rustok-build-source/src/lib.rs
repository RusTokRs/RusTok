//! # RusToK Build Source Archives
//!
//! Deterministic immutable source archives shared by authoring and build workers.

mod writer;

use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use writer::{
    SourceArchiveBuilder, SourceArchiveError, SourceArchiveReceipt, SourceTreeError,
    SourceTreeFile, SourceTreeMaterialization, SourceTreeMaterializer,
};

pub const USTAR_BLOCK_BYTES: usize = 512;
pub const COPY_BUFFER_BYTES: usize = 64 * 1024;
pub const MAX_ARCHIVE_ENTRIES: u32 = 65_536;
pub const CAS_SOURCE_URI_SCHEME: &str = "cas://";
const FINAL_DESCRIPTOR_FILE: &str = "module-artifact-descriptor.json";
static SOURCE_UPLOAD_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveLimits {
    pub max_archive_bytes: u64,
    pub max_extracted_bytes: u64,
    pub max_entries: u32,
}

impl ArchiveLimits {
    pub fn new(
        max_archive_bytes: u64,
        max_extracted_bytes: u64,
        max_entries: u32,
    ) -> Result<Self, CasArchiveError> {
        if max_archive_bytes == 0
            || max_extracted_bytes == 0
            || max_entries == 0
            || max_entries > MAX_ARCHIVE_ENTRIES
        {
            return Err(CasArchiveError::ResourceLimit);
        }
        Ok(Self {
            max_archive_bytes,
            max_extracted_bytes,
            max_entries,
        })
    }
    fn validate(self) -> Result<(), CasArchiveError> {
        Self::new(
            self.max_archive_bytes,
            self.max_extracted_bytes,
            self.max_entries,
        )
        .map(|_| ())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CasArchiveStore {
    root: PathBuf,
}

/// Control-plane writer for the deployment source CAS consumed read-only by
/// isolated build jobs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CasArchivePublisher {
    root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasArchiveReceipt {
    pub source_digest: String,
    pub archive_bytes: u64,
    pub extracted_bytes: u64,
    pub entries: u32,
}

/// Exact logical tree projected from the same authenticated archive stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceTreeEntry {
    Directory,
    File { bytes: u64, digest: String },
}

pub type SourceTreeManifest = BTreeMap<PathBuf, SourceTreeEntry>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedArchiveTree {
    pub receipt: CasArchiveReceipt,
    pub entries: SourceTreeManifest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasArchivePublishReceipt {
    pub source_digest: String,
    pub archive_bytes: u64,
    pub extracted_bytes: u64,
    pub entries: u32,
    pub created: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceArchiveInspector {
    limits: ArchiveLimits,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceArchiveInspection {
    pub source_digest: String,
    pub archive_bytes: u64,
    pub extracted_bytes: u64,
    pub entries: u32,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CasArchiveError {
    #[error("CAS source reference is invalid")]
    InvalidReference,
    #[error("CAS source digest is invalid")]
    InvalidDigest,
    #[error("CAS source archive is unavailable: {0}")]
    Unavailable(String),
    #[error("CAS source archive digest does not match its immutable identity")]
    DigestMismatch,
    #[error("CAS source archive violates the strict USTAR contract")]
    UnsafeArchive,
    #[error("CAS source archive exceeds a materialization resource limit")]
    ResourceLimit,
    #[error("CAS source destination already exists")]
    DestinationExists,
    #[error("CAS source materialization failed: {0}")]
    Io(String),
}

impl CasArchiveStore {
    pub fn new(root: PathBuf) -> Result<Self, CasArchiveError> {
        if !root.is_absolute() {
            return Err(CasArchiveError::Io(
                "CAS source root must be absolute".to_string(),
            ));
        }
        validate_directory(&root)?;
        let root = fs::canonicalize(&root).map_err(io_error)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn materialize(
        &self,
        source_reference: &str,
        source_digest: &str,
        destination: &Path,
        limits: ArchiveLimits,
    ) -> Result<CasArchiveReceipt, CasArchiveError> {
        self.materialize_with_tree(source_reference, source_digest, destination, limits)
            .map(|tree| tree.receipt)
    }

    /// Materialize and retain exact logical tree evidence for a consumer that
    /// must recheck the extracted input before and after external execution.
    pub fn materialize_with_tree(
        &self,
        source_reference: &str,
        source_digest: &str,
        destination: &Path,
        limits: ArchiveLimits,
    ) -> Result<MaterializedArchiveTree, CasArchiveError> {
        limits.validate()?;
        let digest_hex = validate_identity(source_reference, source_digest)?;
        validate_destination(destination)?;
        let direct_path = self.root.join(digest_hex);
        let archive_path = if path_entry_exists(&direct_path)? {
            direct_path
        } else {
            self.root.join(format!("{digest_hex}.tar"))
        };
        let archive =
            open_regular_archive(&archive_path, limits.max_archive_bytes).map_err(|error| {
                match error {
                    CasArchiveError::Io(message) => CasArchiveError::Unavailable(message),
                    error => error,
                }
            })?;
        fs::create_dir(destination).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                CasArchiveError::DestinationExists
            } else {
                io_error(error)
            }
        })?;
        let result = scan_safe_archive_with_tree(
            ArchiveReader::new(archive, limits.max_archive_bytes, None),
            Some(destination),
            limits,
            Some(source_digest),
        )
        .map(|(inspection, entries)| MaterializedArchiveTree {
            receipt: CasArchiveReceipt {
                source_digest: inspection.source_digest,
                archive_bytes: inspection.archive_bytes,
                extracted_bytes: inspection.extracted_bytes,
                entries: inspection.entries,
            },
            entries,
        });
        if result.is_err() {
            remove_created_destination(destination)?;
        }
        result
    }
}

impl CasArchivePublisher {
    pub fn new(root: PathBuf) -> Result<Self, CasArchiveError> {
        if !root.is_absolute() {
            return Err(CasArchiveError::Io(
                "CAS source root must be absolute".to_string(),
            ));
        }
        validate_directory(&root)?;
        let root = fs::canonicalize(&root).map_err(io_error)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Publishes one already packaged source archive without ever exposing
    /// bytes under an unverified digest identity. The temporary file and final
    /// object are on the same filesystem; a hard-link create is the atomic
    /// no-replace commit, so concurrent equal uploads converge and a different
    /// object can never be overwritten.
    pub fn publish(
        &self,
        archive_path: &Path,
        expected_digest: &str,
        limits: ArchiveLimits,
    ) -> Result<CasArchivePublishReceipt, CasArchiveError> {
        limits.validate()?;
        let digest_hex = validate_identity(&format!("cas://{expected_digest}"), expected_digest)?;
        if !archive_path.is_absolute() {
            return Err(CasArchiveError::Io(
                "source archive path must be absolute".into(),
            ));
        }
        let archive = open_regular_archive(archive_path, limits.max_archive_bytes)?;
        let direct_path = self.root.join(digest_hex);
        let tar_path = self.root.join(format!("{digest_hex}.tar"));
        let destination = if path_entry_exists(&direct_path)? {
            direct_path
        } else if path_entry_exists(&tar_path)? {
            tar_path.clone()
        } else {
            direct_path
        };
        let (temporary_path, mut temporary) = create_upload_file(&self.root)?;
        // Parse, hash and mirror the same bytes into the private candidate.
        // Never re-open an input pathname after an independent verification.
        let inspection = match scan_safe_archive(
            ArchiveReader::new(archive, limits.max_archive_bytes, Some(&mut temporary)),
            None,
            limits,
            Some(expected_digest),
        ) {
            Ok(inspection) => inspection,
            Err(error) => {
                remove_upload_file(&temporary_path)?;
                return Err(error);
            }
        };
        if let Err(error) = temporary.sync_all().map_err(io_error) {
            remove_upload_file(&temporary_path)?;
            return Err(error);
        }
        drop(temporary);

        match fs::hard_link(&temporary_path, &destination) {
            Ok(()) => {
                drop(fs::hard_link(&destination, &tar_path));
                fs::remove_file(&temporary_path).map_err(io_error)?;
                Ok(CasArchivePublishReceipt {
                    source_digest: inspection.source_digest,
                    archive_bytes: inspection.archive_bytes,
                    extracted_bytes: inspection.extracted_bytes,
                    entries: inspection.entries,
                    created: true,
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                fs::remove_file(&temporary_path).map_err(io_error)?;
                validate_published_archive(&destination, expected_digest, limits, false)
            }
            Err(error) => {
                remove_upload_file(&temporary_path)?;
                Err(io_error(error))
            }
        }
    }
}

impl SourceArchiveInspector {
    pub fn new(limits: ArchiveLimits) -> Self {
        Self { limits }
    }

    pub fn limits(&self) -> ArchiveLimits {
        self.limits
    }

    pub fn inspect(&self, archive_path: &Path) -> Result<SourceArchiveInspection, CasArchiveError> {
        self.limits.validate()?;
        if !archive_path.is_absolute() {
            return Err(CasArchiveError::Io(
                "source archive path must be absolute".to_string(),
            ));
        }
        let archive = open_regular_archive(archive_path, self.limits.max_archive_bytes)?;
        scan_safe_archive(
            ArchiveReader::new(archive, self.limits.max_archive_bytes, None),
            None,
            self.limits,
            None,
        )
    }
}

fn validate_identity<'a>(
    source_reference: &str,
    source_digest: &'a str,
) -> Result<&'a str, CasArchiveError> {
    let digest_hex = source_digest
        .strip_prefix("sha256:")
        .ok_or(CasArchiveError::InvalidDigest)?;
    if digest_hex.len() != 64
        || !digest_hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(CasArchiveError::InvalidDigest);
    }
    if source_reference != format!("cas://{source_digest}") {
        return Err(CasArchiveError::InvalidReference);
    }
    Ok(digest_hex)
}

fn validate_destination(destination: &Path) -> Result<(), CasArchiveError> {
    if !destination.is_absolute() {
        return Err(CasArchiveError::Io(
            "CAS source destination must be absolute".to_string(),
        ));
    }
    match fs::symlink_metadata(destination) {
        Ok(_) => return Err(CasArchiveError::DestinationExists),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }
    let parent = destination
        .parent()
        .ok_or_else(|| CasArchiveError::Io("CAS source destination has no parent".to_string()))?;
    validate_directory(parent)
}

fn validate_directory(path: &Path) -> Result<(), CasArchiveError> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(CasArchiveError::Io(
            "CAS source path must be a non-symlink directory".to_string(),
        ));
    }
    Ok(())
}

fn path_entry_exists(path: &Path) -> Result<bool, CasArchiveError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

fn validate_published_archive(
    path: &Path,
    expected_digest: &str,
    limits: ArchiveLimits,
    created: bool,
) -> Result<CasArchivePublishReceipt, CasArchiveError> {
    let inspection = SourceArchiveInspector::new(limits).inspect(path)?;
    if inspection.source_digest != expected_digest {
        return Err(CasArchiveError::DigestMismatch);
    }
    Ok(CasArchivePublishReceipt {
        source_digest: inspection.source_digest,
        archive_bytes: inspection.archive_bytes,
        extracted_bytes: inspection.extracted_bytes,
        entries: inspection.entries,
        created,
    })
}

fn create_upload_file(root: &Path) -> Result<(PathBuf, File), CasArchiveError> {
    for _ in 0..64 {
        let sequence = SOURCE_UPLOAD_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!(
            ".source-upload-{}-{sequence}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error)),
        }
    }
    Err(CasArchiveError::Io(
        "could not reserve a unique CAS source upload path".to_string(),
    ))
}

fn remove_upload_file(path: &Path) -> Result<(), CasArchiveError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

/// Open the exact regular object without following a substituted final link.
/// O_NONBLOCK prevents a replaced FIFO from blocking before its type is checked.
fn open_regular_archive(path: &Path, maximum_bytes: u64) -> Result<File, CasArchiveError> {
    let observed = fs::symlink_metadata(path).map_err(io_error)?;
    if observed.file_type().is_symlink() || !observed.is_file() {
        return Err(CasArchiveError::UnsafeArchive);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_PATH | libc::O_NOFOLLOW);
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path).map_err(io_error)?;
    let actual = file.metadata().map_err(io_error)?;
    if !actual.is_file() {
        return Err(CasArchiveError::UnsafeArchive);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if observed.dev() != actual.dev() || observed.ino() != actual.ino() {
            return Err(CasArchiveError::UnsafeArchive);
        }
    }
    #[cfg(target_os = "linux")]
    let (file, actual) = {
        use std::os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt},
        };
        // O_PATH inspected a retained inode without opening a substituted
        // device or FIFO for I/O. Reopen only the kernel's retained handle.
        let reader = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .map_err(io_error)?;
        let reopened = reader.metadata().map_err(io_error)?;
        if !reopened.is_file() || actual.dev() != reopened.dev() || actual.ino() != reopened.ino() {
            return Err(CasArchiveError::UnsafeArchive);
        }
        (reader, reopened)
    };
    if actual.len() > maximum_bytes {
        return Err(CasArchiveError::ResourceLimit);
    }
    Ok(file)
}

/// One bounded byte stream for parsing, hashing and optional private copying.
/// Counts actual headers, file bytes, padding and all trailing terminator bytes.
struct ArchiveReader<'a, R> {
    input: R,
    mirror: Option<&'a mut File>,
    hasher: Sha256,
    bytes: u64,
    maximum_bytes: u64,
    exceeded: bool,
}

impl<'a, R: Read> ArchiveReader<'a, R> {
    fn new(input: R, maximum_bytes: u64, mirror: Option<&'a mut File>) -> Self {
        Self {
            input,
            mirror,
            hasher: Sha256::new(),
            bytes: 0,
            maximum_bytes,
            exceeded: false,
        }
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, CasArchiveError> {
        let remaining = self.maximum_bytes - self.bytes;
        let probe = usize::try_from(remaining.saturating_add(1)).unwrap_or(usize::MAX);
        let maximum = buffer.len().min(probe);
        let count = loop {
            match self.input.read(&mut buffer[..maximum]) {
                Ok(count) => break count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_error(error)),
            }
        };
        let bytes = self
            .bytes
            .checked_add(count as u64)
            .ok_or(CasArchiveError::ResourceLimit)?;
        if bytes > self.maximum_bytes {
            self.exceeded = true;
            return Err(CasArchiveError::ResourceLimit);
        }
        self.bytes = bytes;
        self.hasher.update(&buffer[..count]);
        if let Some(mirror) = &mut self.mirror {
            mirror.write_all(&buffer[..count]).map_err(io_error)?;
        }
        Ok(count)
    }

    fn read_exact(&mut self, mut buffer: &mut [u8]) -> Result<(), CasArchiveError> {
        while !buffer.is_empty() {
            let count = self.read(buffer)?;
            if count == 0 {
                return Err(CasArchiveError::UnsafeArchive);
            }
            buffer = &mut buffer[count..];
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<(), CasArchiveError> {
        let mut buffer = [0_u8; COPY_BUFFER_BYTES];
        while self.read(&mut buffer)? != 0 {}
        Ok(())
    }

    fn digest(&self) -> String {
        format!("sha256:{}", hex::encode(self.hasher.clone().finalize()))
    }

    fn finish(self, extracted_bytes: u64, entries: u32) -> SourceArchiveInspection {
        SourceArchiveInspection {
            source_digest: format!("sha256:{}", hex::encode(self.hasher.finalize())),
            archive_bytes: self.bytes,
            extracted_bytes,
            entries,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArchiveNode {
    ImplicitDirectory,
    Directory,
    File,
}

fn record_archive_path(
    nodes: &mut HashMap<PathBuf, ArchiveNode>,
    path: &Path,
    kind: ArchiveNode,
    maximum_entries: u32,
) -> Result<(), CasArchiveError> {
    for ancestor in path
        .ancestors()
        .skip(1)
        .filter(|path| !path.as_os_str().is_empty())
    {
        if *nodes
            .entry(ancestor.to_path_buf())
            .or_insert(ArchiveNode::ImplicitDirectory)
            == ArchiveNode::File
        {
            return Err(CasArchiveError::UnsafeArchive);
        }
        if nodes.len() > maximum_entries as usize {
            return Err(CasArchiveError::ResourceLimit);
        }
    }
    if let Some(previous) = nodes.insert(path.to_path_buf(), kind)
        && (previous != ArchiveNode::ImplicitDirectory || kind != ArchiveNode::Directory)
    {
        return Err(CasArchiveError::UnsafeArchive);
    }
    if nodes.len() > maximum_entries as usize {
        return Err(CasArchiveError::ResourceLimit);
    }
    Ok(())
}

fn scan_safe_archive<R: Read>(
    archive: ArchiveReader<'_, R>,
    destination_root: Option<&Path>,
    limits: ArchiveLimits,
    expected_digest: Option<&str>,
) -> Result<SourceArchiveInspection, CasArchiveError> {
    scan_safe_archive_with_tree(archive, destination_root, limits, expected_digest)
        .map(|(inspection, _)| inspection)
}

fn scan_safe_archive_with_tree<R: Read>(
    mut archive: ArchiveReader<'_, R>,
    destination_root: Option<&Path>,
    limits: ArchiveLimits,
    expected_digest: Option<&str>,
) -> Result<(SourceArchiveInspection, SourceTreeManifest), CasArchiveError> {
    let parsed = parse_archive(&mut archive, destination_root, limits);
    // A syntax/policy denial is evidence about the requested archive only
    // after its complete bounded byte stream has matched the expected digest.
    // No read of a different pathname can establish that fact.
    if let Some(expected) = expected_digest {
        if matches!(
            parsed,
            Err(CasArchiveError::UnsafeArchive | CasArchiveError::ResourceLimit)
        ) && !archive.exceeded
        {
            archive.drain()?;
        }
        if !archive.exceeded
            && (parsed.is_ok()
                || matches!(
                    parsed,
                    Err(CasArchiveError::UnsafeArchive | CasArchiveError::ResourceLimit)
                ))
            && archive.digest() != expected
        {
            return Err(CasArchiveError::DigestMismatch);
        }
    }
    let (extracted_bytes, entries, tree) = parsed?;
    Ok((archive.finish(extracted_bytes, entries), tree))
}

fn parse_archive<R: Read>(
    archive: &mut ArchiveReader<'_, R>,
    destination_root: Option<&Path>,
    limits: ArchiveLimits,
) -> Result<(u64, u32, SourceTreeManifest), CasArchiveError> {
    let mut extracted_bytes = 0_u64;
    let mut entries = 0_u32;
    let mut nodes = HashMap::new();
    let mut tree = BTreeMap::new();
    let mut has_file = false;
    loop {
        let header = read_block(archive)?;
        if header.iter().all(|byte| *byte == 0) {
            validate_archive_terminator(archive)?;
            if !has_file || !archive.bytes.is_multiple_of(USTAR_BLOCK_BYTES as u64) {
                return Err(CasArchiveError::UnsafeArchive);
            }
            for (path, node) in nodes {
                if node != ArchiveNode::File {
                    tree.insert(path, SourceTreeEntry::Directory);
                }
            }
            return Ok((extracted_bytes, entries, tree));
        }
        if &header[257..263] != b"ustar\0" {
            return Err(CasArchiveError::UnsafeArchive);
        }
        validate_ustar_checksum(&header)?;
        let entry_type = header[156];
        let kind = match entry_type {
            b'5' => ArchiveNode::Directory,
            0 | b'0' => ArchiveNode::File,
            _ => return Err(CasArchiveError::UnsafeArchive),
        };
        let relative_path = ustar_path(&header, kind == ArchiveNode::Directory)?;
        record_archive_path(&mut nodes, &relative_path, kind, limits.max_entries)?;
        entries = entries
            .checked_add(1)
            .ok_or(CasArchiveError::ResourceLimit)?;
        if entries > limits.max_entries {
            return Err(CasArchiveError::ResourceLimit);
        }
        let entry_size = parse_octal(&header[124..136])?;
        if entry_type == b'5' {
            if entry_size != 0 {
                return Err(CasArchiveError::UnsafeArchive);
            }
            if let Some(destination_root) = destination_root {
                let destination = archive_destination(destination_root, &relative_path)?;
                create_archive_directory(&destination)?;
            }
            continue;
        }
        has_file = true;
        extracted_bytes = extracted_bytes
            .checked_add(entry_size)
            .ok_or(CasArchiveError::ResourceLimit)?;
        if extracted_bytes > limits.max_extracted_bytes {
            return Err(CasArchiveError::ResourceLimit);
        }
        let digest = if let Some(destination_root) = destination_root {
            let destination = archive_destination(destination_root, &relative_path)?;
            let parent = destination.parent().ok_or(CasArchiveError::UnsafeArchive)?;
            create_archive_directory(parent)?;
            let mut destination_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
                .map_err(|_| CasArchiveError::UnsafeArchive)?;
            let digest = copy_exact_archive_bytes(archive, &mut destination_file, entry_size)?;
            destination_file.sync_all().map_err(io_error)?;
            digest
        } else {
            copy_exact_archive_bytes(archive, &mut std::io::sink(), entry_size)?
        };
        tree.insert(
            relative_path,
            SourceTreeEntry::File {
                bytes: entry_size,
                digest,
            },
        );
        discard_archive_padding(archive, entry_size)?;
    }
}

fn archive_destination(
    destination_root: &Path,
    relative_path: &Path,
) -> Result<PathBuf, CasArchiveError> {
    let destination = destination_root.join(relative_path);
    if destination.starts_with(destination_root) {
        Ok(destination)
    } else {
        Err(CasArchiveError::UnsafeArchive)
    }
}

fn read_block<R: Read>(
    archive: &mut ArchiveReader<'_, R>,
) -> Result<[u8; USTAR_BLOCK_BYTES], CasArchiveError> {
    let mut block = [0_u8; USTAR_BLOCK_BYTES];
    archive.read_exact(&mut block)?;
    Ok(block)
}

fn validate_archive_terminator<R: Read>(
    archive: &mut ArchiveReader<'_, R>,
) -> Result<(), CasArchiveError> {
    if !read_block(archive)?.iter().all(|byte| *byte == 0) {
        return Err(CasArchiveError::UnsafeArchive);
    }
    let mut buffer = [0_u8; COPY_BUFFER_BYTES];
    loop {
        let read = archive.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        if buffer[..read].iter().any(|byte| *byte != 0) {
            return Err(CasArchiveError::UnsafeArchive);
        }
    }
}

fn validate_ustar_checksum(header: &[u8; USTAR_BLOCK_BYTES]) -> Result<(), CasArchiveError> {
    let expected = parse_octal(&header[148..156])?;
    let actual = header
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if (148..156).contains(&index) {
                u64::from(b' ')
            } else {
                u64::from(*byte)
            }
        })
        .sum::<u64>();
    if expected == actual {
        Ok(())
    } else {
        Err(CasArchiveError::UnsafeArchive)
    }
}

fn ustar_path(
    header: &[u8; USTAR_BLOCK_BYTES],
    directory: bool,
) -> Result<PathBuf, CasArchiveError> {
    let name = archive_path_field(&header[..100])?;
    let prefix = archive_path_field(&header[345..500])?;
    let path = if prefix.is_empty() {
        name
    } else if name.is_empty() {
        prefix
    } else {
        format!("{prefix}/{name}")
    };
    let path = if directory {
        path.strip_suffix('/').unwrap_or(&path)
    } else {
        &path
    };
    if !canonical_source_path(path) {
        return Err(CasArchiveError::UnsafeArchive);
    }
    let path = PathBuf::from(path);
    if forbidden_source_path(&path) {
        return Err(CasArchiveError::UnsafeArchive);
    }
    Ok(path)
}

fn archive_path_field(bytes: &[u8]) -> Result<String, CasArchiveError> {
    if let Some(end) = bytes.iter().position(|byte| *byte == 0)
        && bytes[end..].iter().any(|byte| *byte != 0)
    {
        return Err(CasArchiveError::UnsafeArchive);
    }
    archive_string(bytes)
}

fn archive_string(bytes: &[u8]) -> Result<String, CasArchiveError> {
    let value = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    std::str::from_utf8(value)
        .map(str::to_owned)
        .map_err(|_| CasArchiveError::UnsafeArchive)
}

fn parse_octal(bytes: &[u8]) -> Result<u64, CasArchiveError> {
    let value = archive_string(bytes)?;
    let value = value.trim();
    if value.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(value, 8).map_err(|_| CasArchiveError::UnsafeArchive)
}

fn copy_exact_archive_bytes<R: Read>(
    archive: &mut ArchiveReader<'_, R>,
    destination: &mut impl Write,
    bytes: u64,
) -> Result<String, CasArchiveError> {
    let mut remaining = bytes;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; COPY_BUFFER_BYTES];
    while remaining > 0 {
        let chunk = usize::try_from(remaining.min(buffer.len() as u64))
            .map_err(|_| CasArchiveError::ResourceLimit)?;
        archive.read_exact(&mut buffer[..chunk])?;
        destination.write_all(&buffer[..chunk]).map_err(io_error)?;
        digest.update(&buffer[..chunk]);
        remaining -= u64::try_from(chunk).map_err(|_| CasArchiveError::ResourceLimit)?;
    }
    Ok(format!("sha256:{}", hex::encode(digest.finalize())))
}

fn discard_archive_padding<R: Read>(
    archive: &mut ArchiveReader<'_, R>,
    entry_size: u64,
) -> Result<(), CasArchiveError> {
    let padding = (USTAR_BLOCK_BYTES as u64 - (entry_size % USTAR_BLOCK_BYTES as u64))
        % USTAR_BLOCK_BYTES as u64;
    let mut remaining = padding;
    let mut buffer = [0_u8; USTAR_BLOCK_BYTES];
    while remaining > 0 {
        let chunk = usize::try_from(remaining).map_err(|_| CasArchiveError::ResourceLimit)?;
        archive.read_exact(&mut buffer[..chunk])?;
        if buffer[..chunk].iter().any(|byte| *byte != 0) {
            return Err(CasArchiveError::UnsafeArchive);
        }
        remaining -= u64::try_from(chunk).map_err(|_| CasArchiveError::ResourceLimit)?;
    }
    Ok(())
}

fn create_archive_directory(path: &Path) -> Result<(), CasArchiveError> {
    fs::create_dir_all(path).map_err(io_error)?;
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(CasArchiveError::UnsafeArchive);
    }
    Ok(())
}

fn canonical_source_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(canonical_source_component)
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn canonical_source_component(part: &str) -> bool {
    if part.is_empty() || part.ends_with(['.', ' ']) {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Shared ingress policy for archive writer, inspector and extractor.
fn forbidden_source_path(relative: &Path) -> bool {
    let parts: Vec<_> = relative
        .components()
        .filter_map(|part| match part {
            Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .collect();
    matches!(parts.first().copied(), Some(".git" | "target"))
        || parts.as_slice() == [FINAL_DESCRIPTOR_FILE]
        || parts.windows(2).any(|pair| {
            pair[0] == ".cargo"
                && matches!(
                    pair[1],
                    "config" | "config.toml" | "credentials" | "credentials.toml"
                )
        })
}

fn remove_created_destination(destination: &Path) -> Result<(), CasArchiveError> {
    match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir_all(destination).map_err(io_error)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
        Ok(_) => Err(CasArchiveError::Io(
            "created archive destination changed before cleanup".into(),
        )),
    }
}

fn io_error(error: impl std::fmt::Display) -> CasArchiveError {
    CasArchiveError::Io(error.to_string())
}

#[cfg(test)]
mod publisher_tests {
    use std::fs;

    use uuid::Uuid;

    use super::*;

    fn limits() -> ArchiveLimits {
        ArchiveLimits::new(1024 * 1024, 1024 * 1024, 128).expect("test limits")
    }

    fn archive_fixture(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (name, contents) in entries {
            let mut header = [0_u8; USTAR_BLOCK_BYTES];
            header[..name.len()].copy_from_slice(name.as_bytes());
            let size = format!("{:011o}", contents.len());
            header[124..135].copy_from_slice(size.as_bytes());
            header[148..156].fill(b' ');
            header[156] = b'0';
            header[257..263].copy_from_slice(b"ustar\0");
            let checksum = header.iter().map(|byte| u64::from(*byte)).sum::<u64>();
            header[148..154].copy_from_slice(format!("{checksum:06o}").as_bytes());
            header[154] = 0;
            bytes.extend_from_slice(&header);
            bytes.extend_from_slice(contents);
            bytes.resize(bytes.len().next_multiple_of(USTAR_BLOCK_BYTES), 0);
        }
        bytes.extend_from_slice(&[0; 2 * USTAR_BLOCK_BYTES]);
        bytes
    }

    fn scan_fixture(
        bytes: &[u8],
        limits: ArchiveLimits,
    ) -> Result<SourceArchiveInspection, CasArchiveError> {
        scan_safe_archive(
            ArchiveReader::new(std::io::Cursor::new(bytes), limits.max_archive_bytes, None),
            None,
            limits,
            None,
        )
    }

    #[test]
    fn materialized_tree_is_derived_from_authenticated_payloads() {
        let root =
            std::env::temp_dir().join(format!("rustok-source-tree-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let mut bytes = archive_fixture(&[
            ("nested/source.rs", b"verified"),
            ("empty", b""),
            ("vacant", b""),
        ]);
        let directory = &mut bytes[3 * USTAR_BLOCK_BYTES..4 * USTAR_BLOCK_BYTES];
        directory[156] = b'5';
        directory[148..156].fill(b' ');
        let checksum = directory.iter().map(|byte| u64::from(*byte)).sum::<u64>();
        directory[148..154].copy_from_slice(format!("{checksum:06o}").as_bytes());
        directory[154] = 0;
        let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
        fs::write(root.join(digest.strip_prefix("sha256:").unwrap()), &bytes).unwrap();
        let tree = CasArchiveStore::new(root.clone())
            .unwrap()
            .materialize_with_tree(
                &format!("cas://{digest}"),
                &digest,
                &root.join("extracted"),
                limits(),
            )
            .unwrap();
        assert_eq!(tree.receipt.source_digest, digest);
        assert_eq!(tree.receipt.extracted_bytes, 8);
        assert_eq!(tree.entries.len(), 4);
        assert_eq!(
            tree.entries.get(Path::new("vacant")),
            Some(&SourceTreeEntry::Directory)
        );
        assert_eq!(
            tree.entries.get(Path::new("nested")),
            Some(&SourceTreeEntry::Directory)
        );
        for (name, content) in [
            ("nested/source.rs", b"verified".as_slice()),
            ("empty", b"".as_slice()),
        ] {
            assert_eq!(
                tree.entries.get(Path::new(name)),
                Some(&SourceTreeEntry::File {
                    bytes: content.len() as u64,
                    digest: format!("sha256:{}", hex::encode(Sha256::digest(content))),
                })
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exact_stream_bounds_include_every_terminator_byte() {
        let mut bytes = archive_fixture(&[("src/lib.rs", b"same content")]);
        let bounded = ArchiveLimits::new(bytes.len() as u64, 1024, 2).unwrap();
        let inspection = scan_fixture(&bytes, bounded).unwrap();
        assert_eq!(inspection.archive_bytes, bytes.len() as u64);
        assert_eq!(
            inspection.source_digest,
            format!("sha256:{}", hex::encode(Sha256::digest(&bytes)))
        );
        bytes.extend_from_slice(&[0; USTAR_BLOCK_BYTES]);
        assert_eq!(
            scan_fixture(&bytes, bounded),
            Err(CasArchiveError::ResourceLimit)
        );
        // Actual stream length is capped even when its original metadata was smaller.
        bytes.truncate(bytes.len() - USTAR_BLOCK_BYTES + 1);
        assert_eq!(
            scan_fixture(&bytes, limits()),
            Err(CasArchiveError::UnsafeArchive)
        );
    }

    #[test]
    fn inspector_rejects_noncanonical_paths_and_file_directory_collisions() {
        for path in [
            "a/./b",
            "a//b",
            "../escape",
            "a\\b",
            "a:b",
            "a/NUL.txt",
            "a/COM1",
            "a/alias.",
            ".cargo/config.toml",
            "nested/.cargo/config",
            "nested/.cargo/credentials.toml",
            ".git/config",
            "target/cache",
            "module-artifact-descriptor.json",
        ] {
            let bytes = archive_fixture(&[(path, b"data")]);
            assert_eq!(
                scan_fixture(&bytes, limits()),
                Err(CasArchiveError::UnsafeArchive),
                "{path}"
            );
        }
        for entries in [
            [("a", b"file".as_slice()), ("a/b", b"child".as_slice())],
            [("a/b", b"child".as_slice()), ("a", b"file".as_slice())],
        ] {
            assert_eq!(
                scan_fixture(&archive_fixture(&entries), limits()),
                Err(CasArchiveError::UnsafeArchive)
            );
        }
        let bytes = archive_fixture(&[("a/b/c", b"data")]);
        assert_eq!(
            scan_fixture(&bytes, ArchiveLimits::new(10240, 1024, 2).unwrap()),
            Err(CasArchiveError::ResourceLimit)
        );
        assert_eq!(
            scan_fixture(&[0; USTAR_BLOCK_BYTES * 2], limits()),
            Err(CasArchiveError::UnsafeArchive)
        );
    }

    #[cfg(unix)]
    #[test]
    fn opened_archive_is_not_replaced_between_hash_and_extraction() {
        let root =
            std::env::temp_dir().join(format!("rustok-source-exact-stream-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let original = archive_fixture(&[("source.txt", b"verified")]);
        let replacement = archive_fixture(&[("source.txt", b"swapped!")]);
        let expected = format!("sha256:{}", hex::encode(Sha256::digest(&original)));
        let path = root.join(expected.strip_prefix("sha256:").unwrap());
        fs::write(&path, &original).unwrap();
        let opened = open_regular_archive(&path, limits().max_archive_bytes).unwrap();
        fs::rename(&path, root.join("old")).unwrap();
        fs::write(&path, &replacement).unwrap();
        let extracted = root.join("extracted");
        fs::create_dir(&extracted).unwrap();
        let result = scan_safe_archive(
            ArchiveReader::new(opened, limits().max_archive_bytes, None),
            Some(&extracted),
            limits(),
            Some(&expected),
        )
        .unwrap();
        assert_eq!(result.source_digest, expected);
        assert_eq!(fs::read(extracted.join("source.txt")).unwrap(), b"verified");

        let rejected = root.join("rejected");
        let store = CasArchiveStore::new(root.clone()).unwrap();
        assert_eq!(
            store.materialize(&format!("cas://{expected}"), &expected, &rejected, limits()),
            Err(CasArchiveError::DigestMismatch)
        );
        assert!(!rejected.exists());
        fs::write(&path, b"wrong malformed archive").unwrap();
        assert_eq!(
            store.materialize(&format!("cas://{expected}"), &expected, &rejected, limits()),
            Err(CasArchiveError::DigestMismatch)
        );
        assert!(!rejected.exists());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), &path).unwrap();
        fs::write(
            root.join(format!("{}.tar", expected.strip_prefix("sha256:").unwrap())),
            &original,
        )
        .unwrap();
        assert_eq!(
            store.materialize(&format!("cas://{expected}"), &expected, &rejected, limits()),
            Err(CasArchiveError::UnsafeArchive)
        );
        assert!(!rejected.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn publisher_commits_once_and_revalidates_existing_content() {
        let root = std::env::temp_dir().join(format!("rustok-source-cas-{}", Uuid::new_v4()));
        let source = root.join("source");
        let cas = root.join("cas");
        let archive = root.join("source.tar");
        fs::create_dir_all(&source).expect("source directory");
        fs::create_dir(&cas).expect("CAS directory");
        fs::write(source.join("source.txt"), b"immutable source\n").expect("source file");
        let packaged = SourceArchiveBuilder::new(limits())
            .write(&source, &archive)
            .expect("source archive");
        let publisher = CasArchivePublisher::new(cas.clone()).expect("publisher");

        let first = publisher
            .publish(&archive, &packaged.source_digest, limits())
            .expect("first publication");
        let repeated = publisher
            .publish(&archive, &packaged.source_digest, limits())
            .expect("repeated publication");

        assert!(first.created);
        assert!(!repeated.created);
        assert_eq!(first.source_digest, repeated.source_digest);
        assert_eq!(first.archive_bytes, repeated.archive_bytes);

        let digest_hex = packaged
            .source_digest
            .strip_prefix("sha256:")
            .expect("digest prefix");
        fs::write(cas.join(format!("{digest_hex}.tar")), b"corrupted")
            .expect("corrupt published object");
        assert!(matches!(
            publisher.publish(&archive, &packaged.source_digest, limits()),
            Err(CasArchiveError::DigestMismatch | CasArchiveError::UnsafeArchive)
        ));

        fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn publisher_never_commits_under_a_mismatched_digest() {
        let root = std::env::temp_dir().join(format!("rustok-source-cas-{}", Uuid::new_v4()));
        let source = root.join("source");
        let cas = root.join("cas");
        let archive = root.join("source.tar");
        fs::create_dir_all(&source).expect("source directory");
        fs::create_dir(&cas).expect("CAS directory");
        fs::write(source.join("source.txt"), b"immutable source\n").expect("source file");
        SourceArchiveBuilder::new(limits())
            .write(&source, &archive)
            .expect("source archive");
        let publisher = CasArchivePublisher::new(cas.clone()).expect("publisher");
        let mismatched = format!("sha256:{}", "f".repeat(64));

        assert_eq!(
            publisher.publish(&archive, &mismatched, limits()),
            Err(CasArchiveError::DigestMismatch)
        );
        assert_eq!(
            fs::read_dir(&cas).expect("CAS listing").count(),
            0,
            "a mismatched upload must leave no visible or temporary object"
        );

        fs::remove_dir_all(root).expect("remove test root");
    }
}

#[cfg(test)]
mod contract_tests;
