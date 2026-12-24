//! Process construction shared by the diagnostic and offline native probes.

use std::{io, process::Stdio};

use rustok_runtime::NativeRoleProbeSnapshot;
use tokio::process::Command;

mod termination;
pub(crate) use termination::{confirm_clean_exit, terminate_after_failure, terminate_owned_child};

pub(crate) fn command(snapshot: &NativeRoleProbeSnapshot) -> io::Result<Command> {
    let mut command = Command::new(snapshot.executable());
    command
        .current_dir(snapshot.working_directory())
        .env_clear()
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.env("SystemRoot", system_root()?);
    Ok(command)
}

#[cfg(windows)]
fn system_root() -> io::Result<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

    let mut path = vec![0; 32_768];
    // SAFETY: the pointer is a writable UTF-16 buffer of the supplied length.
    let length = unsafe { GetSystemWindowsDirectoryW(path.as_mut_ptr(), path.len() as u32) };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length as usize >= path.len() {
        return Err(io::Error::other(
            "Windows system directory exceeds the native path bound",
        ));
    }
    Ok(std::ffi::OsString::from_wide(&path[..length as usize]))
}
