//! Process construction shared by the diagnostic and offline native probes.

use std::{io, process::Stdio};

use rustok_runtime::NativeRoleProbeSnapshot;
use tokio::process::{Child, Command};

#[cfg(target_os = "linux")]
mod group;

mod termination;
pub(crate) use termination::{
    confirm_clean_exit, terminate_after_failure, terminate_owned_child, terminate_raw_child,
};

/// Stock native child ownership always includes a distinct Linux process
/// group. Raw borrows are only for pipe access and non-reaping observation;
/// settlement goes through the methods below.
pub(crate) struct OwnedNativeChild {
    child: Child,
    settlement: Settlement,
}

#[derive(Clone, Copy)]
enum Settlement {
    Pending,
    Observed,
    Failed,
    Forced,
}

impl OwnedNativeChild {
    pub(crate) fn from_spawned(child: Child) -> io::Result<Self> {
        let owned = Self {
            child,
            settlement: Settlement::Pending,
        };
        validate_drain_child(&owned.child)?;
        Ok(owned)
    }

    pub(crate) fn is_running(&mut self) -> io::Result<bool> {
        if !child_running(&mut self.child)? {
            return Ok(false);
        }
        validate_drain_child(&self.child)?;
        Ok(true)
    }

    pub(crate) async fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        match self.settlement {
            Settlement::Observed => return self.cached_status(),
            Settlement::Failed | Settlement::Forced => {
                return Err(io::Error::other(
                    "native process stop is not clean-drain evidence",
                ));
            }
            Settlement::Pending => {}
        }
        match wait_clean_child(&mut self.child).await {
            Ok(status) => {
                self.settlement = Settlement::Observed;
                Ok(status)
            }
            Err(error) => {
                self.settlement = Settlement::Failed;
                Err(error)
            }
        }
    }

    pub(crate) async fn terminate(&mut self) -> io::Result<std::process::ExitStatus> {
        if matches!(self.settlement, Settlement::Observed | Settlement::Forced) {
            return self.cached_status();
        }
        // Persist the non-clean disposition before any non-cancellable
        // signal. A cancelled forced stop cannot become clean by retry.
        self.settlement = Settlement::Failed;
        let status = terminate_raw_child(&mut self.child).await?;
        self.settlement = Settlement::Forced;
        Ok(status)
    }

    fn cached_status(&mut self) -> io::Result<std::process::ExitStatus> {
        self.child
            .try_wait()?
            .ok_or_else(|| io::Error::other("owned native exit status missing"))
    }
}

impl std::ops::Deref for OwnedNativeChild {
    type Target = Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl std::ops::DerefMut for OwnedNativeChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

impl Drop for OwnedNativeChild {
    fn drop(&mut self) {
        // Cancellation cannot await, but signal the exact unreaped group
        // before Tokio's own direct-child kill-on-drop/reaper takes over.
        signal_abandoned_child(&mut self.child);
    }
}

pub(crate) fn child_running(child: &mut Child) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        group::running(child)
    }
    #[cfg(windows)]
    {
        child.try_wait().map(|status| status.is_none())
    }
}

/// The public borrowed drain must also prove the isolated group on Linux.
pub(crate) fn validate_drain_child(child: &Child) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        group::validate(child)
    }
    #[cfg(windows)]
    {
        if child.id().is_some() {
            Ok(())
        } else {
            Err(io::Error::other("native child has exited"))
        }
    }
}

pub(crate) async fn wait_clean_child(child: &mut Child) -> io::Result<std::process::ExitStatus> {
    #[cfg(target_os = "linux")]
    {
        group::wait_clean(child).await
    }
    #[cfg(windows)]
    {
        child.wait().await
    }
}

pub(crate) fn signal_abandoned_child(child: &mut Child) {
    if child.id().is_none() {
        return;
    }
    #[cfg(target_os = "linux")]
    let result = group::signal_owned_group(child);
    #[cfg(windows)]
    let result = child.start_kill();
    if let Err(error) = result {
        tracing::warn!(kind = ?error.kind(), "abandoned native child containment unconfirmed");
    }
}

pub(crate) fn command(snapshot: &NativeRoleProbeSnapshot) -> io::Result<Command> {
    let mut command = Command::new(snapshot.executable());
    command
        .current_dir(snapshot.working_directory())
        .env_clear()
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    command.process_group(0);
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
