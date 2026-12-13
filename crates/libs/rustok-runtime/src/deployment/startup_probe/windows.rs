//! Private executable snapshot on a Windows volume with persistent ACLs.

use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::null_mut,
};

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateDirectoryW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ,
        GetVolumeInformationByHandleW,
    },
    System::SystemServices::FILE_PERSISTENT_ACLS,
};

#[derive(Debug)]
pub(super) struct PrivateDirectory(PathBuf);

impl PrivateDirectory {
    pub(super) fn create(work: &Path) -> io::Result<Self> {
        let work = fs::canonicalize(work)?;
        let volume_path = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&work)?;
        let mut flags = 0;
        // SAFETY: the handle is open and only one valid output pointer is supplied.
        if unsafe {
            GetVolumeInformationByHandleW(
                volume_path.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if flags & FILE_PERSISTENT_ACLS == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native snapshots require persistent Windows ACLs",
            ));
        }

        let path = work.join(format!("native-probe-{}", uuid::Uuid::new_v4()));
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // Protected DACL; full rights for SYSTEM and the object's owner only.
        // Propagate to files/subdirectories created inside this private directory.
        let sddl: Vec<_> = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;OW)"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        // SAFETY: strings are NUL terminated, output is writable, and a
        // successful conversion allocates the descriptor for LocalFree.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: descriptor remains alive until CreateDirectoryW returns.
        let result = if unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) } != 0 {
            Ok(Self(path))
        } else {
            Err(io::Error::last_os_error())
        };
        // SAFETY: this is the allocation returned by the successful conversion.
        unsafe { LocalFree(descriptor) };
        result
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::warn!(%error, "could not remove the private Windows candidate snapshot");
        }
    }
}

pub(super) fn pin_executable(path: &Path) -> io::Result<File> {
    // Permit loading/readback, not opening this verified file for writes or deletion.
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_windows_copy_stays_pinned_until_cleanup() {
        let directory = PrivateDirectory::create(&std::env::temp_dir()).unwrap();
        let path = directory.path().join("candidate.exe");
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        let pin = pin_executable(&path).unwrap();
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::remove_file(&path).is_err());
        assert!(
            std::process::Command::new(&path)
                .args(["--list", "--exact", "no-tests-match-this"])
                .output()
                .unwrap()
                .status
                .success()
        );
        drop(pin);
        drop(directory);
        assert!(!path.exists());
    }
}
