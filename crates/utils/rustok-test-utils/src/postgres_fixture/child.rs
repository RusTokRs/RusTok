//! Child processes owned by a PostgreSQL fixture, independent of worker lifetime.

use super::CleanupFailure;
use std::{
    io,
    process::{ExitStatus, Output},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::Mutex as AsyncMutex,
};

const REAP_TIMEOUT: Duration = Duration::from_secs(5);
type SharedChild = Arc<AsyncMutex<Child>>;

/// A handle to a direct child registered with the fixture supervisor.
///
/// Dropping the handle or cancelling a wait does not relinquish ownership.
/// Spawn only direct children that do not leave independent descendants.
pub struct PostgresChild {
    child: SharedChild,
}

impl PostgresChild {
    /// Wait for exit and reap the process. The caller may bound this wait
    /// with a timeout; the supervisor still owns the child.
    pub async fn wait(&self) -> io::Result<ExitStatus> {
        self.child.lock().await.wait().await
    }

    /// Probe the direct child's exit status without waiting for it to exit.
    /// The handle remains registered, even after the status is collected.
    /// As with other operations, this waits for exclusive access to the child.
    pub async fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.child.lock().await.try_wait()
    }

    /// Kill a live child and wait for its exit, including during a deliberate
    /// service restart. The supervisor retries cleanup if this fails.
    pub async fn terminate(&self) -> io::Result<()> {
        tokio::time::timeout(REAP_TIMEOUT, async {
            let mut child = self.child.lock().await;
            if child.try_wait()?.is_none() {
                child.start_kill()?;
                child.wait().await?;
            }
            Ok(())
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "fixture child reap timed out"))?
    }

    /// Consume the handle to collect piped output and reap the child. Read
    /// both pipes concurrently with waiting so a full pipe cannot deadlock.
    /// After cancellation the supervisor still owns the process, but partial
    /// output is discarded. Configure stdout/stderr on the command first.
    pub async fn wait_with_output(self) -> io::Result<Output> {
        async fn read_pipe<R: AsyncRead + Unpin>(pipe: Option<R>) -> io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                pipe.read_to_end(&mut bytes).await?;
            }
            Ok(bytes)
        }

        let mut child = self.child.lock().await;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (status, stdout, stderr) =
            tokio::try_join!(child.wait(), read_pipe(stdout), read_pipe(stderr))?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct ChildRegistry {
    children: Arc<Mutex<Vec<SharedChild>>>,
}

impl ChildRegistry {
    pub(super) fn spawn(&self, command: &mut Command) -> io::Result<PostgresChild> {
        // No await between spawn and registration. Cancellation cannot lose a
        // live child. kill_on_drop is only a fallback for runtime shutdown.
        let mut children = self.children.lock().unwrap();
        let child = Arc::new(AsyncMutex::new(command.kill_on_drop(true).spawn()?));
        children.push(Arc::clone(&child));
        Ok(PostgresChild { child })
    }

    pub(super) async fn reap_all(&self) -> Vec<CleanupFailure> {
        let children = std::mem::take(&mut *self.children.lock().unwrap());
        let mut failures = Vec::new();
        for child in children.into_iter().rev() {
            if let Err(error) = (PostgresChild { child }).terminate().await {
                failures.push(CleanupFailure::ReapChild(error));
            }
        }
        failures
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[tokio::test]
    async fn successful_child_output_is_collected_and_reaped() {
        let registry = ChildRegistry::default();
        let child = registry
            .spawn(
                Command::new("sh")
                    .args(["-c", "printf stdout; printf stderr >&2"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .unwrap();
        let process = Arc::clone(&child.child);
        let output = tokio::time::timeout(REAP_TIMEOUT, child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"stdout");
        assert_eq!(output.stderr, b"stderr");
        assert!(process.lock().await.id().is_none());
        assert!(registry.reap_all().await.is_empty());
    }

    #[tokio::test]
    async fn cancelled_output_wait_leaves_child_owned_until_reaped() {
        let registry = ChildRegistry::default();
        let child = registry
            .spawn(
                Command::new("sleep")
                    .arg("60")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .unwrap();
        let process = Arc::clone(&child.child);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), child.wait_with_output())
                .await
                .is_err()
        );
        assert!(registry.reap_all().await.is_empty());
        let mut child = process.lock().await;
        assert!(child.id().is_none(), "registry must reap, not only signal");
        assert!(!child.wait().await.unwrap().success());
    }

    #[tokio::test]
    async fn child_exit_probe_preserves_ownership_and_cached_status() {
        let registry = ChildRegistry::default();
        let running = registry.spawn(Command::new("sleep").arg("60")).unwrap();
        assert!(running.try_wait().await.unwrap().is_none());

        let exited = registry
            .spawn(Command::new("sh").args(["-c", "exit 7"]))
            .unwrap();
        let status = tokio::time::timeout(REAP_TIMEOUT, async {
            loop {
                if let Some(status) = exited.try_wait().await.unwrap() {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(status.code(), Some(7));
        assert_eq!(exited.wait().await.unwrap(), status);
        assert_eq!(exited.try_wait().await.unwrap(), Some(status));

        let process = Arc::clone(&running.child);
        drop(running);
        assert!(registry.reap_all().await.is_empty());
        assert!(
            process.lock().await.id().is_none(),
            "probe must not relinquish ownership"
        );
        assert_eq!(exited.try_wait().await.unwrap(), Some(status));
    }

    #[tokio::test]
    async fn dropped_handle_and_explicit_restart_are_both_safe() {
        let registry = ChildRegistry::default();
        let first = registry.spawn(Command::new("sleep").arg("60")).unwrap();
        first.terminate().await.unwrap();
        let second = registry.spawn(Command::new("sleep").arg("60")).unwrap();
        let process = Arc::clone(&second.child);
        drop(second);
        assert!(registry.reap_all().await.is_empty());
        assert!(process.lock().await.id().is_none());
        assert!(!first.wait().await.unwrap().success());
    }
}
