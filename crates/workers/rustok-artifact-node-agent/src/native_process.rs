//! Process construction shared by the diagnostic and offline native probes.

use std::{io, process::Stdio};

use rustok_runtime::NativeRoleProbeSnapshot;
use tokio::process::{Child, Command};

pub(crate) const NATIVE_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(15);

#[cfg(target_os = "linux")]
mod group;
#[cfg(target_os = "linux")]
mod parent_death;

mod stop_guard;
pub(crate) use stop_guard::{NativeEofEscalation, NativeStopHandle};
mod termination;
pub(crate) use termination::{
    confirm_clean_exit, terminate_after_failure, terminate_owned_child, terminate_raw_child,
};

/// Stock native child ownership always includes a distinct Linux process
/// group. The raw child never escapes: pipe extraction, observation and
/// settlement are distinct operations, so an independent watchdog cannot
/// race a raw reaper or accidentally signal a reused numeric group.
pub(crate) struct OwnedNativeChild {
    child: Child,
    stop: NativeStopHandle,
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
    pub(crate) fn from_spawned(mut child: Child) -> io::Result<Self> {
        let stop = match NativeStopHandle::new(&child) {
            Ok(stop) => stop,
            Err(error) => {
                signal_abandoned_child(&mut child);
                return Err(error);
            }
        };
        Ok(Self {
            child,
            stop,
            settlement: Settlement::Pending,
        })
    }

    pub(crate) fn id(&self) -> Option<u32> {
        self.child.id()
    }

    pub(crate) fn take_stdin(&mut self) -> Option<tokio::process::ChildStdin> {
        self.child.stdin.take()
    }

    pub(crate) fn take_stdout(&mut self) -> Option<tokio::process::ChildStdout> {
        self.child.stdout.take()
    }

    pub(crate) fn stop_handle(&self) -> NativeStopHandle {
        self.stop.clone()
    }

    pub(crate) fn is_running(&mut self) -> io::Result<bool> {
        if !self.stop.permits_observation()? {
            return Ok(false);
        }
        #[cfg(target_os = "linux")]
        if !child_running(&mut self.child)? {
            return Ok(false);
        }
        #[cfg(windows)]
        if self.stop.try_reap(&mut self.child, true)?.is_some() {
            return Ok(false);
        }
        validate_drain_child(&self.child)?;
        self.stop.permits_observation()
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
        let result = self.wait_owned_clean().await;
        match result {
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

    async fn wait_owned_clean(&mut self) -> io::Result<std::process::ExitStatus> {
        #[cfg(target_os = "linux")]
        {
            group::observe_clean(&self.child).await?;
            self.stop
                .try_reap(&mut self.child, true)?
                .ok_or_else(|| io::Error::other("observed native leader exit missing"))
        }
        #[cfg(windows)]
        {
            self.wait_owned_windows(true).await
        }
    }

    #[cfg(windows)]
    async fn wait_owned_windows(&mut self, clean: bool) -> io::Result<std::process::ExitStatus> {
        loop {
            if let Some(status) = self.stop.try_reap(&mut self.child, clean)? {
                return Ok(status);
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    }

    pub(crate) async fn terminate(&mut self) -> io::Result<std::process::ExitStatus> {
        if matches!(self.settlement, Settlement::Observed | Settlement::Forced) {
            return self.cached_status();
        }
        // Persist the non-clean disposition before any non-cancellable signal.
        self.settlement = Settlement::Failed;
        drop(self.take_stdin());
        #[cfg(target_os = "linux")]
        let status = {
            group::observe_forced(&self.child, || self.stop.force_owned()).await?;
            self.stop
                .try_reap(&mut self.child, false)?
                .ok_or_else(|| io::Error::other("forced native leader exit missing"))?
        };
        #[cfg(windows)]
        let status = {
            self.stop.force_owned()?;
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                self.wait_owned_windows(false),
            )
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "owned child reap timed out"))??
        };
        self.settlement = Settlement::Forced;
        Ok(status)
    }

    fn cached_status(&mut self) -> io::Result<std::process::ExitStatus> {
        self.child
            .try_wait()?
            .ok_or_else(|| io::Error::other("owned native exit status missing"))
    }
}

impl Drop for OwnedNativeChild {
    fn drop(&mut self) {
        // Seal the capability before Tokio drops/reaps the original Child.
        if let Err(error) = self.stop.abandon() {
            tracing::warn!(kind = ?error.kind(), "abandoned native child containment unconfirmed");
        }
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
    command_for_paths(snapshot.executable(), snapshot.working_directory())
}

fn command_for_paths(
    executable: &std::path::Path,
    working_directory: &std::path::Path,
) -> io::Result<Command> {
    let mut command = Command::new(executable);
    command
        .current_dir(working_directory)
        .env_clear()
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    {
        command.process_group(0);
        parent_death::configure(&mut command);
    }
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
