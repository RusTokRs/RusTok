//! Exact ownership of trusted native host subprocesses. This is local
//! containment and settlement, not provider authority or a security sandbox.

use std::{
    io,
    process::{Child as StdChild, Command, ExitStatus, Stdio},
};

use crate::NativeRoleProbeSnapshot;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};

#[cfg(unix)]
mod group;
#[cfg(target_os = "linux")]
mod parent_death;

mod abandon;
mod stop_guard;
pub use stop_guard::{NativeEofEscalation, NativeStopHandle};

/// Stock native child ownership always includes a distinct Unix process
/// group (Windows retains the exact direct process handle). The raw child never escapes: pipe extraction, observation and
/// settlement are distinct operations, so an independent watchdog cannot
/// race a raw reaper or accidentally signal a reused numeric group.
pub struct OwnedNativeChild {
    // StdChild::id remains numeric after wait. Remove the raw child on the
    // first successful reap, so no owned call can address that PID again.
    child: Option<StdChild>,
    status: Option<ExitStatus>,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    stop: NativeStopHandle,
    settlement: Settlement,
}

#[derive(Debug, thiserror::Error)]
pub enum NativeSpawnError {
    #[error("native launch did not start: {0}")]
    Start(#[source] io::Error),
    #[error("native child setup failed: {0}; forced exit confirmed")]
    SetupStopped(#[source] io::Error),
    #[error("native child setup failed: {0}; termination unconfirmed")]
    SetupUnconfirmed(#[source] io::Error),
}

#[derive(Clone, Copy)]
enum Settlement {
    Pending,
    Observed,
    Failed,
    Forced,
}

impl OwnedNativeChild {
    pub async fn spawn(command: &mut Command) -> Result<Self, NativeSpawnError> {
        Self::spawn_with_registration(command, |child| child.register_pipes(false)).await
    }

    /// Authoring commands explicitly opt in to a separately captured stderr
    /// pipe. The default path refuses an unexpected stderr pipe, preserving
    /// the narrower native-role and private-storage output contracts.
    pub async fn spawn_with_stderr(command: &mut Command) -> Result<Self, NativeSpawnError> {
        Self::spawn_with_registration(command, |child| child.register_pipes(true)).await
    }

    async fn spawn_with_registration(
        command: &mut Command,
        register: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> Result<Self, NativeSpawnError> {
        // Tokio Command::spawn creates the OS process before registering its
        // async pipes/reaper. Keep the std child from the OS creation boundary
        // and establish its signal owner before attempting any async adapter.
        abandon::ensure_reaper().map_err(NativeSpawnError::Start)?;
        #[cfg(unix)]
        isolate_unix_command(command);
        let child = command.spawn().map_err(NativeSpawnError::Start)?;
        let stop = match NativeStopHandle::new(&child) {
            Ok(stop) => stop,
            Err(error) => {
                abandon::stop_and_reap(child);
                return Err(NativeSpawnError::SetupUnconfirmed(error));
            }
        };
        let mut owned = Self {
            child: Some(child),
            status: None,
            stdin: None,
            stdout: None,
            stderr: None,
            stop,
            settlement: Settlement::Pending,
        };
        if let Err(error) = register(&mut owned) {
            // The exact child is still owned even if one pipe was already
            // converted. Force settlement before returning a setup error;
            // cancellation during settlement uses the same Drop guard.
            return match owned.terminate().await {
                Ok(_) => Err(NativeSpawnError::SetupStopped(error)),
                Err(cleanup) => {
                    tracing::warn!(kind = ?cleanup.kind(), "native pipe setup cleanup unconfirmed");
                    Err(NativeSpawnError::SetupUnconfirmed(error))
                }
            };
        }
        Ok(owned)
    }

    fn register_pipes(&mut self, capture_stderr: bool) -> io::Result<()> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| io::Error::other("native child missing during pipe setup"))?;
        if !capture_stderr && child.stderr.is_some() {
            return Err(io::Error::other("native child stderr pipe is unsupported"));
        }
        self.stdin = child.stdin.take().map(ChildStdin::from_std).transpose()?;
        self.stdout = child.stdout.take().map(ChildStdout::from_std).transpose()?;
        self.stderr = child.stderr.take().map(ChildStderr::from_std).transpose()?;
        Ok(())
    }

    pub fn id(&self) -> Option<u32> {
        self.child.as_ref().map(StdChild::id)
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    pub fn stop_handle(&self) -> NativeStopHandle {
        self.stop.clone()
    }

    pub fn is_running(&mut self) -> io::Result<bool> {
        if !self.stop.permits_observation()? || self.child.is_none() {
            return Ok(false);
        }
        #[cfg(unix)]
        {
            let pid = group::exact_group_pid(group::child_pid(self.id())?)?;
            if group::exited_without_reaping(pid)? {
                return Ok(false);
            }
        }
        #[cfg(windows)]
        if self.try_reap(true)?.is_some() {
            return Ok(false);
        }
        self.stop.permits_observation()
    }

    fn try_reap(&mut self, clean: bool) -> io::Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(self.status);
        };
        let status = self.stop.try_reap(child, clean)?;
        if status.is_some() {
            self.status = status;
            drop(self.child.take());
        }
        Ok(status)
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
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

    /// Observe exit while retaining the original waitable child. A caller
    /// can concurrently drain bounded pipes and still force the original
    /// process group if EOF never arrives. Linux additionally rejects live
    /// residual members; other Unix and Windows do not prove tree emptiness.
    pub async fn observe_exit(&mut self) -> io::Result<()> {
        if matches!(self.settlement, Settlement::Failed | Settlement::Forced) {
            return Err(io::Error::other(
                "native process stop is not clean-drain evidence",
            ));
        }
        if self.child.is_none() && self.status.is_some() {
            return Ok(());
        }
        let result = self.observe_owned_exit().await;
        if result.is_err() {
            self.settlement = Settlement::Failed;
        }
        result
    }

    async fn observe_owned_exit(&mut self) -> io::Result<()> {
        if !self.stop.permits_observation()? {
            return Err(io::Error::other("native process forced or detached"));
        }
        #[cfg(unix)]
        group::observe_clean(group::child_pid(self.id())?).await?;
        #[cfg(windows)]
        {
            while !self.stop.exited_without_reaping()? {
                tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            }
        }
        if !self.stop.permits_observation()? {
            return Err(io::Error::other("native process forced or detached"));
        }
        Ok(())
    }

    async fn wait_owned_clean(&mut self) -> io::Result<ExitStatus> {
        self.observe_exit().await?;
        self.try_reap(true)?
            .ok_or_else(|| io::Error::other("observed native leader exit missing"))
    }

    #[cfg(windows)]
    async fn wait_owned_windows(&mut self, clean: bool) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.try_reap(clean)? {
                return Ok(status);
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    }

    pub async fn terminate(&mut self) -> io::Result<ExitStatus> {
        if matches!(self.settlement, Settlement::Observed | Settlement::Forced) {
            return self.cached_status();
        }
        self.settlement = Settlement::Failed;
        drop(self.take_stdin());
        // A partial setup may still have a raw standard stdin; close it too.
        if let Some(child) = self.child.as_mut() {
            drop(child.stdin.take());
        }
        #[cfg(unix)]
        let status = {
            group::observe_forced(group::child_pid(self.id())?, || self.stop.force_owned()).await?;
            self.try_reap(false)?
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

    fn cached_status(&self) -> io::Result<ExitStatus> {
        self.status
            .ok_or_else(|| io::Error::other("owned native exit status missing"))
    }
}

impl Drop for OwnedNativeChild {
    fn drop(&mut self) {
        drop(self.stdin.take());
        drop(self.stdout.take());
        drop(self.stderr.take());
        let Some(child) = self.child.take() else {
            return;
        };
        // Seal the shared watchdog first. The reaper receives the exclusive
        // original handle only after all signal access has been detached.
        if let Err(error) = self.stop.abandon() {
            tracing::warn!(kind = ?error.kind(), "abandoned native child containment unconfirmed");
            abandon::stop_and_reap(child);
        } else {
            abandon::reap(child);
        }
    }
}

pub fn child_running(child: &mut Child) -> io::Result<bool> {
    #[cfg(unix)]
    {
        group::running(child)
    }
    #[cfg(windows)]
    {
        child.try_wait().map(|status| status.is_none())
    }
}

/// The public borrowed drain must also prove the isolated group on Linux.
pub fn validate_drain_child(child: &Child) -> io::Result<()> {
    #[cfg(unix)]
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

pub async fn wait_clean_child(child: &mut Child) -> io::Result<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        group::wait_clean(child).await
    }
    #[cfg(windows)]
    {
        child.wait().await
    }
}

pub fn signal_abandoned_child(child: &mut Child) {
    if child.id().is_none() {
        return;
    }
    #[cfg(unix)]
    let result = group::signal_owned_group(child);
    #[cfg(windows)]
    let result = child.start_kill();
    if let Err(error) = result {
        tracing::warn!(kind = ?error.kind(), "abandoned native child containment unconfirmed");
    }
}

/// Explicitly stop a borrowed, still-owned child. Linux also confirms
/// the original process group before reaping the leader.
pub async fn terminate_raw_child(child: &mut Child) -> io::Result<ExitStatus> {
    drop(child.stdin.take());
    #[cfg(unix)]
    {
        // A raw previously reaped leader cannot establish original group
        // quiescence or safely address its old PGID.
        group::terminate(child).await
    }
    #[cfg(windows)]
    {
        const FORCE_STOP_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if let Err(error) = child.start_kill() {
            return child.try_wait()?.ok_or(error);
        }
        tokio::time::timeout(FORCE_STOP_LIMIT, child.wait())
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "owned child reap timed out"))?
    }
}

/// Configure a Unix command before raw spawn. Owned launches do this at
/// their OS creation boundary; externally borrowed children remain their
/// caller's spawn responsibility.
#[cfg(unix)]
pub fn isolate_unix_command(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    #[cfg(target_os = "linux")]
    parent_death::configure(command);
}

/// Build the cleared-environment role command from a verified snapshot.
/// This does not start or isolate a process. Use `OwnedNativeChild::spawn`,
/// or explicitly configure isolation before a caller-owned raw spawn.
pub fn command(snapshot: &NativeRoleProbeSnapshot) -> io::Result<Command> {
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
        .stdin(Stdio::null());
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{cell::Cell, path::Path, time::Duration};

    #[tokio::test]
    async fn partial_pipe_registration_failure_forces_and_reaps_original_child() {
        let pid = Cell::new(None);
        let mut command = command_for_paths(Path::new("/bin/sleep"), Path::new("/")).unwrap();
        command
            .arg("60")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let result = OwnedNativeChild::spawn_with_registration(&mut command, |owned| {
            pid.set(owned.id());
            // Exercise the actual stdin adapter before injecting the second
            // adapter's error, with the original OS child still retained.
            let child = owned.child.as_mut().unwrap();
            owned.stdin = Some(ChildStdin::from_std(child.stdin.take().unwrap())?);
            Err(io::Error::other("injected stdout registration failure"))
        })
        .await;
        assert!(matches!(result, Err(NativeSpawnError::SetupStopped(_))));
        let pid = group::child_pid(pid.get()).unwrap();
        assert_eq!(
            group::exited_without_reaping(pid)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[tokio::test]
    async fn cancellation_during_setup_failure_transfers_exact_child_to_reaper() {
        use std::{
            future::{Future, poll_fn},
            task::Poll,
        };
        let pid = Cell::new(None);
        let mut command = command_for_paths(Path::new("/bin/sleep"), Path::new("/")).unwrap();
        command.arg("60").stdin(Stdio::piped());
        let mut attempt = Box::pin(OwnedNativeChild::spawn_with_registration(
            &mut command,
            |owned| {
                pid.set(owned.id());
                Err(io::Error::other("injected registration failure"))
            },
        ));
        // The first force attempt occurs before the bounded asynchronous
        // group observation yields. Cancel while that observation is pending.
        poll_fn(|cx| match attempt.as_mut().poll(cx) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(_) => panic!("fixture did not reach cancellable settlement"),
        })
        .await;
        drop(attempt);
        await_reaped(group::child_pid(pid.get()).unwrap()).await;
    }

    #[tokio::test]
    async fn abandoned_standard_child_is_reaped_without_a_tokio_child() {
        let mut command = command_for_paths(Path::new("/bin/sleep"), Path::new("/")).unwrap();
        command.arg("60");
        let child = OwnedNativeChild::spawn(&mut command).await.unwrap();
        let pid = group::child_pid(child.id()).unwrap();
        drop(child);
        await_reaped(pid).await;
    }

    async fn await_reaped(pid: libc::pid_t) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match group::exited_without_reaping(pid) {
                    Err(error) if error.raw_os_error() == Some(libc::ECHILD) => break,
                    Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                    Err(error) => panic!("unexpected child inspection error: {error}"),
                }
            }
        })
        .await
        .unwrap();
    }
}
