//! A signal capability for exactly one retained native process. A watchdog
//! may signal independently, but only the child owner may settle/reap.
//! Force, final reap and abandonment are serialized: no numeric Linux
//! group is targeted after releasing the original waitable leader.

use std::{
    io,
    process::ExitStatus,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    process::Child,
    sync::oneshot,
    time::{Instant, sleep, sleep_until},
};

#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, BorrowedHandle, OwnedHandle};

#[derive(Clone)]
pub(crate) struct NativeStopHandle {
    inner: Arc<Mutex<StopState>>,
}

/// The signal is intentionally drop-only. Its owner is the sole writer
/// task, so close cannot be announced while a frame is still in flight.
pub(crate) struct NativeEofEscalation {
    closed: Option<oneshot::Sender<Instant>>,
}

impl Drop for NativeEofEscalation {
    fn drop(&mut self) {
        if let Some(closed) = self.closed.take()
            && closed.send(Instant::now()).is_err()
        {
            tracing::warn!("native stop watchdog is no longer observing EOF");
        }
    }
}

struct StopState {
    forced: bool,
    detached: bool,
    #[cfg(target_os = "linux")]
    group: libc::pid_t,
    #[cfg(windows)]
    process: OwnedHandle,
}

impl NativeStopHandle {
    pub(super) fn new(child: &Child) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let group = super::group::exact_group(child)?;
        #[cfg(windows)]
        let process = {
            let raw = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("native child process handle missing"))?;
            // SAFETY: the original Child retains this actual process handle
            // throughout the synchronous duplication. No PID lookup occurs.
            unsafe { BorrowedHandle::borrow_raw(raw) }.try_clone_to_owned()?
        };
        Ok(Self {
            inner: Arc::new(Mutex::new(StopState {
                forced: false,
                detached: false,
                #[cfg(target_os = "linux")]
                group,
                #[cfg(windows)]
                process,
            })),
        })
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, StopState>> {
        self.inner
            .lock()
            .map_err(|_| io::Error::other("native process ownership guard poisoned"))
    }

    pub(super) fn permits_observation(&self) -> io::Result<bool> {
        let state = self.lock()?;
        Ok(!state.forced && !state.detached)
    }

    /// Force intent is sticky before any signal, even if the signal fails.
    /// A detached/reaped target cannot be addressed through an old PGID.
    fn force(&self) -> io::Result<bool> {
        let mut state = self.lock()?;
        state.force()
    }

    pub(super) fn force_owned(&self) -> io::Result<()> {
        self.force().map(drop)
    }

    /// The only final reaper for stock child owners. This is synchronous
    /// under the same short lock as signaling, with no await or IO scan.
    pub(super) fn try_reap(
        &self,
        child: &mut Child,
        clean: bool,
    ) -> io::Result<Option<ExitStatus>> {
        let mut state = self.lock()?;
        if clean && state.forced {
            return Err(io::Error::other(
                "native process was subject to forced stop; no clean drain evidence",
            ));
        }
        let status = child.try_wait()?;
        if status.is_some() {
            state.detached = true;
        }
        Ok(status)
    }

    pub(super) fn abandon(&self) -> io::Result<()> {
        let mut state = self.lock()?;
        let result = state.force();
        // The caller drops the Child immediately after this operation.
        // Even if signal failed, never address its old group again.
        state.detached = true;
        result.map(drop)
    }

    /// Arm before the writer task starts. Its sender is dropped when the
    /// sole writer closes, regardless of the supervisor's next poll.
    /// The independent actor signals only, never reaps or emits receipts.
    pub(crate) fn watchdog(self, grace: Duration) -> NativeEofEscalation {
        let (closed, wait) = oneshot::channel();
        // Deliberately detached: joining the writer must not cancel or wait
        // for this finite escalation task. The guarded owner remains sole reaper.
        drop(tokio::spawn(async move {
            // The writer's drop records EOF time, not the later instant
            // this watchdog happens to be polled. A stalled task cannot
            // turn an already elapsed grace into a new full window.
            let due = match wait.await {
                Ok(closed_at) => closed_at + grace,
                Err(_) => {
                    tracing::warn!("native stop watchdog lost the EOF timestamp");
                    Instant::now()
                }
            };
            sleep_until(due).await;
            // Retry briefly for cooperating group children that were still
            // settling. A completed owner reap/abandonment ends the loop.
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                match self.force() {
                    Ok(false) => return,
                    Ok(true) if Instant::now() < until => {
                        sleep(Duration::from_millis(100)).await;
                    }
                    Ok(true) => {
                        tracing::warn!(
                            "native stop watchdog signaled retained process; owner settlement still required"
                        );
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "native stop watchdog signal unconfirmed");
                        return;
                    }
                }
            }
        }));
        NativeEofEscalation {
            closed: Some(closed),
        }
    }
}

impl StopState {
    fn force(&mut self) -> io::Result<bool> {
        if self.detached {
            return Ok(false);
        }
        self.forced = true;
        #[cfg(target_os = "linux")]
        super::group::signal_group(self.group)?;
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
            use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
            let handle = self.process.as_raw_handle();
            // SAFETY: this owned duplicate denotes the original process.
            // The zero-time wait detects a process that already exited.
            if unsafe { WaitForSingleObject(handle, 0) } != WAIT_OBJECT_0
                && unsafe { TerminateProcess(handle, 1) } == 0
            {
                let error = io::Error::last_os_error();
                // An ordinary exit can race termination. Keep the actual
                // signal error unless that exact handle is now signaled.
                if unsafe { WaitForSingleObject(handle, 0) } != WAIT_OBJECT_0 {
                    return Err(error);
                }
            }
        }
        Ok(true)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use crate::native_process::OwnedNativeChild;
    use tokio::process::Command;

    #[tokio::test]
    async fn retained_signal_capability_is_terminal_after_reap_or_abandonment() {
        let raw = Command::new("/bin/sh")
            .process_group(0)
            .args(["-c", "exit 0"])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut child = OwnedNativeChild::from_spawned(raw).unwrap();
        let stop = child.stop_handle();
        assert!(child.wait().await.unwrap().success());
        assert!(!stop.force().unwrap());

        let raw = Command::new("/bin/sleep")
            .process_group(0)
            .arg("60")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let child = OwnedNativeChild::from_spawned(raw).unwrap();
        let stop = child.stop_handle();
        drop(child);
        assert!(!stop.force().unwrap());
    }
}
