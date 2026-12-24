//! Descriptor-relative build output access. The worker opens the directory
//! before any external build tool starts and never follows a job-selected link.
use rustok_build_source::{SourceTreeEntry, SourceTreeManifest};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::time::Instant;

#[derive(Debug, thiserror::Error)]
pub enum OutputError {
    #[error("build file or directory is invalid")]
    Invalid,
    #[error("build file exceeds byte limit")]
    ResourceLimit,
    #[error("build filesystem I/O unavailable: {0}")]
    Unavailable(io::ErrorKind),
}

/// Local inode/version evidence only; atime is deliberately excluded because
/// verification itself reads the file. This is not a cross-host mount proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileVersion {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    links: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileVersion {
    fn from_metadata(metadata: &std::fs::Metadata) -> Result<Self, OutputError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
                size: metadata.len(),
                mode: metadata.mode(),
                links: metadata.nlink(),
                modified: (metadata.mtime(), metadata.mtime_nsec()),
                changed: (metadata.ctime(), metadata.ctime_nsec()),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            Err(OutputError::Unavailable(io::ErrorKind::Unsupported))
        }
    }
}

// Enumerate the complete bounded tree using retained directory handles. Every
// leaf is bound to its expected input digest, including empty files and dirs.
pub(crate) fn verify_exact_tree(
    root: &OutputDirectory,
    expected: &SourceTreeManifest,
    maximum_directory_entries: usize,
    deadline: Instant,
) -> Result<BTreeMap<PathBuf, FileVersion>, OutputError> {
    let mut versions = BTreeMap::new();
    let mut pending = vec![(PathBuf::new(), root.clone())];
    while let Some((prefix, directory)) = pending.pop() {
        if Instant::now() >= deadline {
            return Err(OutputError::ResourceLimit);
        }
        let before = directory.version()?;
        for name in directory.names(maximum_directory_entries)? {
            if Instant::now() >= deadline {
                return Err(OutputError::ResourceLimit);
            }
            let path = prefix.join(&name);
            match expected.get(&path) {
                Some(SourceTreeEntry::Directory) => pending.push((path, directory.child(&name)?)),
                Some(SourceTreeEntry::File { bytes, digest }) => {
                    let (length, actual_digest, version) =
                        directory.stream_with_version(&name, &mut io::sink(), *bytes, deadline)?;
                    if length != *bytes
                        || &actual_digest != digest
                        || versions.insert(path, version).is_some()
                    {
                        return Err(OutputError::Invalid);
                    }
                }
                None => return Err(OutputError::Invalid),
            }
        }
        if directory.version()? != before || versions.insert(prefix, before).is_some() {
            return Err(OutputError::Invalid);
        }
    }
    if versions.len() != expected.len() + 1 {
        return Err(OutputError::Invalid);
    }
    Ok(versions)
}

#[derive(Clone, Debug)]
pub struct OutputDirectory {
    directory: Arc<File>,
}

impl OutputDirectory {
    pub fn open(path: &Path) -> Result<Self, OutputError> {
        if !path.is_absolute() {
            return Err(OutputError::Invalid);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let directory = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .map_err(classify)?;
            if !directory.metadata().map_err(classify)?.is_dir() {
                return Err(OutputError::Invalid);
            }
            Ok(Self {
                directory: Arc::new(directory),
            })
        }
        #[cfg(not(unix))]
        {
            Err(OutputError::Unavailable(io::ErrorKind::Unsupported))
        }
    }

    /// An opened directory is the source of truth. A replacement path
    /// cannot become the job's output directory.
    pub(crate) fn ensure_current_path(&self, path: &Path) -> Result<(), OutputError> {
        let current = Self::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let original = self.directory.metadata().map_err(classify)?;
            let present = current.directory.metadata().map_err(classify)?;
            if original.dev() != present.dev() || original.ino() != present.ino() {
                return Err(OutputError::Invalid);
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = current;
            Err(OutputError::Unavailable(io::ErrorKind::Unsupported))
        }
    }

    pub(crate) fn read(&self, name: &str, maximum_bytes: u64) -> Result<Vec<u8>, OutputError> {
        let file = self.open_leaf(name, false)?;
        let before = file.metadata().map_err(classify)?;
        if !is_private_regular(&before) || before.len() == 0 {
            return Err(OutputError::Invalid);
        }
        if before.len() > maximum_bytes {
            return Err(OutputError::ResourceLimit);
        }
        let mut bytes = Vec::new();
        // Validate the actual bytes read, not just a stale stat result.
        (&file)
            .take(maximum_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(classify)?;
        if bytes.len() as u64 > maximum_bytes {
            return Err(OutputError::ResourceLimit);
        }
        let after = file.metadata().map_err(classify)?;
        if !is_private_regular(&after)
            || bytes.is_empty()
            || bytes.len() as u64 != before.len()
            || !same_observed_version(&before, &after)
        {
            return Err(OutputError::Invalid);
        }
        Ok(bytes)
    }

    /// Traverse one retained child directory; intermediate symlinks are
    /// never followed when importing a dependency-cache file.
    #[cfg(target_os = "linux")]
    pub(crate) fn child(&self, name: &str) -> Result<Self, OutputError> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = valid_leaf(name)?;
        // SAFETY: the retained parent and NUL-terminated leaf outlive openat.
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(classify(io::Error::last_os_error()));
        }
        // SAFETY: successful openat returns a separately owned descriptor.
        let directory = unsafe { File::from_raw_fd(fd) };
        Ok(Self {
            directory: Arc::new(directory),
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn child(&self, _name: &str) -> Result<Self, OutputError> {
        Err(OutputError::Unavailable(io::ErrorKind::Unsupported))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn names(&self, maximum: usize) -> Result<Vec<String>, OutputError> {
        use std::os::fd::AsRawFd;
        let mut names = Vec::new();
        for entry in std::fs::read_dir(format!("/proc/self/fd/{}", self.directory.as_raw_fd()))
            .map_err(classify)?
        {
            if names.len() >= maximum {
                return Err(OutputError::ResourceLimit);
            }
            names.push(
                entry
                    .map_err(classify)?
                    .file_name()
                    .into_string()
                    .map_err(|_| OutputError::Invalid)?,
            );
        }
        names.sort_unstable();
        Ok(names)
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn names(&self, _maximum: usize) -> Result<Vec<String>, OutputError> {
        Err(OutputError::Unavailable(io::ErrorKind::Unsupported))
    }

    pub(crate) fn version(&self) -> Result<FileVersion, OutputError> {
        FileVersion::from_metadata(&self.directory.metadata().map_err(classify)?)
    }

    /// Stream from the exact checked inode to a create-only private file,
    /// hashing the bytes actually copied and bounding both bytes and time.
    pub(crate) fn stream_to(
        &self,
        name: &str,
        destination: &mut impl Write,
        maximum_bytes: u64,
        deadline: tokio::time::Instant,
    ) -> Result<(u64, String), OutputError> {
        self.stream_with_version(name, destination, maximum_bytes, deadline)
            .map(|(bytes, digest, _)| (bytes, digest))
    }

    pub(crate) fn stream_with_version(
        &self,
        name: &str,
        destination: &mut impl Write,
        maximum_bytes: u64,
        deadline: tokio::time::Instant,
    ) -> Result<(u64, String, FileVersion), OutputError> {
        let mut file = self.open_leaf(name, false)?;
        let before = file.metadata().map_err(classify)?;
        // An exact zero-byte source entry is valid; callers providing a
        // positive upper bound still require nonempty artifact/cache bytes.
        if !is_private_regular(&before) || (before.len() == 0 && maximum_bytes != 0) {
            return Err(OutputError::Invalid);
        }
        if before.len() > maximum_bytes {
            return Err(OutputError::ResourceLimit);
        }
        let mut bytes = 0_u64;
        let mut digest = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(OutputError::ResourceLimit);
            }
            let probe = usize::try_from(maximum_bytes.saturating_sub(bytes).saturating_add(1))
                .unwrap_or(usize::MAX)
                .min(buffer.len());
            let count = file.read(&mut buffer[..probe]).map_err(classify)?;
            if count == 0 {
                break;
            }
            bytes = bytes
                .checked_add(count as u64)
                .ok_or(OutputError::ResourceLimit)?;
            if bytes > maximum_bytes {
                return Err(OutputError::ResourceLimit);
            }
            destination.write_all(&buffer[..count]).map_err(classify)?;
            digest.update(&buffer[..count]);
        }
        let after = file.metadata().map_err(classify)?;
        if !is_private_regular(&after)
            || bytes != before.len()
            || !same_observed_version(&before, &after)
        {
            return Err(OutputError::Invalid);
        }
        Ok((
            bytes,
            format!("sha256:{}", hex::encode(digest.finalize())),
            FileVersion::from_metadata(&after)?,
        ))
    }

    pub(crate) fn open_checked(&self, name: &str) -> Result<File, OutputError> {
        self.open_leaf(name, false)
    }

    pub(crate) fn write_new(&self, name: &str, bytes: &[u8]) -> Result<(), OutputError> {
        let mut file = self.open_leaf(name, true)?;
        if !is_private_regular(&file.metadata().map_err(classify)?) {
            return Err(OutputError::Invalid);
        }
        file.write_all(bytes).map_err(classify)?;
        file.sync_all().map_err(classify)?;
        if !is_private_regular(&file.metadata().map_err(classify)?) {
            return Err(OutputError::Invalid);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn open_leaf(&self, name: &str, create: bool) -> Result<File, OutputError> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = valid_leaf(name)?;
        let flags = libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if create {
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NONBLOCK | libc::O_NOCTTY
            } else {
                // Inspect the exact inode without opening a FIFO/device for I/O.
                libc::O_PATH
            };
        // SAFETY: the Arc owns a live directory fd throughout this call,
        // name is a live NUL-terminated single leaf, and the mode is provided
        // for O_CREAT.
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                flags,
                0o600 as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(classify(io::Error::last_os_error()));
        }
        // SAFETY: successful openat returns a new, exclusively owned fd.
        let entry = unsafe { File::from_raw_fd(fd) };
        if create {
            return Ok(entry);
        }
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let exact = entry.metadata().map_err(classify)?;
        if !is_private_regular(&exact) {
            return Err(OutputError::Invalid);
        }
        // Only the kernel's handle to this retained inode is followed. The
        // untrusted directory entry is never reopened; procfs is required by
        // the Linux process owner as well.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(format!("/proc/self/fd/{}", entry.as_raw_fd()))
            .map_err(classify)?;
        let opened = file.metadata().map_err(classify)?;
        if !is_private_regular(&opened)
            || exact.dev() != opened.dev()
            || exact.ino() != opened.ino()
        {
            return Err(OutputError::Invalid);
        }
        Ok(file)
    }

    #[cfg(not(target_os = "linux"))]
    fn open_leaf(&self, _name: &str, _create: bool) -> Result<File, OutputError> {
        Err(OutputError::Unavailable(io::ErrorKind::Unsupported))
    }
}

#[cfg(target_os = "linux")]
fn valid_leaf(name: &str) -> Result<std::ffi::CString, OutputError> {
    use std::path::Component;
    let mut parts = Path::new(name).components();
    if !matches!(parts.next(), Some(Component::Normal(_)))
        || parts.next().is_some()
        || name.contains('/')
        || name.contains('\\')
    {
        return Err(OutputError::Invalid);
    }
    std::ffi::CString::new(name).map_err(|_| OutputError::Invalid)
}

// A regular file linked elsewhere is not exclusive job output. Do not read
// it, even when its name is correct.
fn is_private_regular(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.is_file() && metadata.nlink() == 1
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

fn same_observed_version(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        before.len() == after.len()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        let _ = (before, after);
        false
    }
}

fn classify(error: io::Error) -> OutputError {
    if matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists | io::ErrorKind::NotADirectory
    ) || error.raw_os_error() == Some(libc::ELOOP)
    {
        OutputError::Invalid
    } else {
        OutputError::Unavailable(error.kind())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    fn directory() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("rustok-output-fd-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn refuses_links_special_files_and_actual_size_overflow() {
        let root = directory();
        let output = OutputDirectory::open(&root).unwrap();
        fs::write(root.join("exact"), b"abcd").unwrap();
        assert_eq!(output.read("exact", 4).unwrap(), b"abcd");
        assert!(matches!(
            output.read("exact", 3),
            Err(OutputError::ResourceLimit)
        ));
        fs::hard_link(root.join("exact"), root.join("hard")).unwrap();
        assert!(matches!(output.read("hard", 4), Err(OutputError::Invalid)));
        assert!(matches!(output.read("exact", 4), Err(OutputError::Invalid)));
        symlink(root.join("exact"), root.join("link")).unwrap();
        assert!(matches!(output.read("link", 4), Err(OutputError::Invalid)));
        fs::create_dir(root.join("child")).unwrap();
        assert!(matches!(output.read("child", 4), Err(OutputError::Invalid)));
        assert!(matches!(
            output.read("../outside", 4),
            Err(OutputError::Invalid)
        ));
        let fifo =
            std::ffi::CString::new(root.join("fifo").as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: test-only NUL-terminated path in our fresh directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(matches!(output.read("fifo", 4), Err(OutputError::Invalid)));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retained_directory_cannot_be_redirected_by_replacement_and_write_is_create_only() {
        let root = directory();
        let job = root.join("output");
        let moved = root.join("moved");
        fs::create_dir(&job).unwrap();
        fs::write(job.join("component.wasm"), b"original").unwrap();
        let output = OutputDirectory::open(&job).unwrap();
        fs::rename(&job, &moved).unwrap();
        fs::create_dir(&job).unwrap();
        fs::write(job.join("component.wasm"), b"foreign").unwrap();
        assert!(matches!(
            output.ensure_current_path(&job),
            Err(OutputError::Invalid)
        ));
        assert_eq!(output.read("component.wasm", 128).unwrap(), b"original");
        output.write_new("descriptor.json", b"verified").unwrap();
        assert_eq!(
            fs::read(moved.join("descriptor.json")).unwrap(),
            b"verified"
        );
        assert!(!job.join("descriptor.json").exists());
        assert!(matches!(
            output.write_new("descriptor.json", b"replacement"),
            Err(OutputError::Invalid)
        ));
        fs::remove_dir_all(root).unwrap();
    }
}
