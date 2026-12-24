//! Failure-only cleanup of the original standard child. No caller may use
//! this path as evidence of clean drain or release a managed launch fence.

use std::{
    io,
    process::Child,
    sync::{OnceLock, mpsc},
    time::Duration,
};

static REAPER: OnceLock<io::Result<mpsc::Sender<Child>>> = OnceLock::new();

/// Reserve the independent abandonment path before creating any OS child.
/// Starting a fresh reaper thread only after async registration failed could
/// fail for the same resource-exhaustion reason and lose the child again.
pub(super) fn ensure_reaper() -> io::Result<()> {
    reaper().map(|_| ())
}

fn reaper() -> io::Result<&'static mpsc::Sender<Child>> {
    REAPER
        .get_or_init(|| {
            let (send, receive) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("native-child-reaper".into())
                .spawn(move || reap_loop(receive))?;
            drop(thread);
            Ok(send)
        })
        .as_ref()
        .map_err(|error| io::Error::new(error.kind(), error.to_string()))
}

struct PendingChild {
    child: Child,
    warned: bool,
}

fn reap_loop(receive: mpsc::Receiver<Child>) {
    let mut pending = Vec::<PendingChild>::new();
    loop {
        // The thread is idle when there are no abandoned children and never
        // blocks on an uninterruptible child, so one stuck process cannot
        // prevent settlement of other exact handles.
        let next = if pending.is_empty() {
            receive
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            receive.recv_timeout(Duration::from_millis(50))
        };
        match next {
            Ok(child) => pending.push(PendingChild {
                child,
                warned: false,
            }),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if pending.is_empty() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        pending.retain_mut(|entry| match entry.child.try_wait() {
            Ok(Some(_)) => false,
            Ok(None) => true,
            Err(error) => {
                if !entry.warned {
                    tracing::warn!(kind = ?error.kind(), "native abandoned child reap unconfirmed");
                    entry.warned = true;
                }
                #[cfg(target_os = "linux")]
                if error.raw_os_error() == Some(libc::ECHILD) {
                    // The kernel no longer recognizes this child; never
                    // recover it by numeric PID or report clean evidence.
                    return false;
                }
                true
            }
        });
    }
}

/// Used before a stop guard could be installed, or after it was detached
/// and its signal failed. Never signal a possibly reaped numeric PID.
pub(super) fn stop_and_reap(mut child: Child) {
    drop(child.stdin.take());
    #[cfg(target_os = "linux")]
    let result = super::group::child_pid(Some(child.id())).and_then(|pid| {
        match super::group::signal_group(pid) {
            Ok(()) => Ok(()),
            Err(group_error) => {
                tracing::warn!(kind = ?group_error.kind(), "native abandoned group signal unconfirmed");
                // A group mismatch must not suppress direct-child cleanup,
                // but an independent reaper could have consumed the PID.
                if super::group::exited_without_reaping(pid)? {
                    Ok(())
                } else {
                    child.kill()
                }
            }
        }
    });
    #[cfg(windows)]
    let result = child.kill();
    if let Err(error) = result {
        tracing::warn!(kind = ?error.kind(), "native abandoned child signal unconfirmed");
    }
    reap(child);
}

/// A dropped std Child is not automatically reaped. After synchronous
/// force intent, transfer its exact handle to the prestarted reaper if exit
/// is not yet observable. It never signals, writes receipts or blocks a
/// Tokio worker/runtime shutdown.
pub(super) fn reap(mut child: Child) {
    drop(child.stdin.take());
    drop(child.stdout.take());
    drop(child.stderr.take());
    match child.try_wait() {
        Ok(Some(_)) => return,
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(kind = ?error.kind(), "native abandoned child initial reap unconfirmed")
        }
    }
    // The reaper was started before OS creation. A disconnected queue is
    // an unexpected failure, not permission to infer that the child exited.
    match reaper() {
        Ok(send) => {
            if let Err(error) = send.send(child) {
                tracing::error!("native abandoned child reaper disconnected; exit unconfirmed");
                let mut child = error.0;
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    tracing::error!("native abandoned child exit remains unconfirmed");
                }
            }
        }
        Err(error) => {
            tracing::error!(kind = ?error.kind(), "native abandoned child reaper unavailable")
        }
    }
}
