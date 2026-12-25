//! Child processes owned by a PostgreSQL fixture, independent of worker lifetime.

use super::CleanupFailure;
use std::{
    io,
    process::{ExitStatus, Output},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex as AsyncMutex,
};

const REAP_TIMEOUT: Duration = Duration::from_secs(5);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(10);
type SharedChild = Arc<AsyncMutex<Child>>;

/// A handle to a direct child registered with the fixture supervisor.
///
/// Dropping the handle or cancelling a wait does not relinquish ownership.
/// For a trusted tree-owning command, the explicit completion contract
/// retains databases if successful descendant settlement is unconfirmed.
pub struct PostgresChild {
    child: SharedChild,
    output_claimed: Arc<AtomicBool>,
    completion: Option<Arc<AtomicBool>>,
}

impl PostgresChild {
    /// Return the registered direct child's current OS process ID, if any.
    /// This is a diagnostic/protocol observation, not an authority to signal
    /// an unrelated process. Reaping remains owned by this registry.
    pub async fn id(&self) -> Option<u32> {
        self.child.lock().await.id()
    }

    /// Take only the configured control stdin. Stdout and stderr remain
    /// available to bounded output collection, including when stdout is
    /// redirected to an owner log. Taking stdin never transfers ownership.
    pub async fn take_stdin(&self) -> io::Result<ChildStdin> {
        self.child
            .lock()
            .await
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("fixture child stdin unavailable"))
    }

    /// Take the interactive stdin/stdout pipes without transferring process
    /// ownership. Both must be configured up front. A dropped pipe or client
    /// does not unregister the child; the supervisor still reaps it.
    pub async fn take_piped_io(&self) -> io::Result<(ChildStdin, ChildStdout)> {
        let mut child = self.child.lock().await;
        if child.stdin.is_none() || child.stdout.is_none() {
            return Err(io::Error::other(
                "fixture child requires piped stdin and stdout",
            ));
        }
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other("fixture child pipes unavailable"));
        };
        Ok((input, output))
    }

    /// Wait for exit and reap the process. Close any still-owned stdin
    /// (as Tokio Child::wait does). Waiting does not hold the process lock
    /// across exit, so supervisor termination can proceed even if this
    /// observer is retained in a different task.
    pub async fn wait(&self) -> io::Result<ExitStatus> {
        {
            let mut child = self.child.lock().await;
            drop(child.stdin.take());
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
        }
        loop {
            tokio::time::sleep(EXIT_POLL_INTERVAL).await;
            if let Some(status) = self.try_wait().await? {
                return Ok(status);
            }
        }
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
        self.collect_output(None).await
    }

    /// Collect both streams concurrently, with a strict byte cap per stream.
    /// Collection is single-use, including after overflow or cancellation.
    /// Partial output is discarded without relinquishing registered child
    /// ownership; use `wait`, `try_wait` or `terminate` for later status/cleanup.
    pub async fn wait_with_output_bounded(
        &self,
        max_bytes_per_stream: usize,
    ) -> io::Result<Output> {
        self.collect_output(Some(max_bytes_per_stream)).await
    }

    /// After a successful exit AND the command-specific descendant completion
    /// evidence has been checked, settle a registered completion contract.
    /// This deliberately does not infer descendant cleanup from a kill or an
    /// unsuccessful exit. The caller must verify the trusted command's proof.
    pub async fn confirm_descendant_completion(&self) -> io::Result<()> {
        let completion = self
            .completion
            .as_ref()
            .ok_or_else(|| io::Error::other("no descendant completion contract"))?;
        if !self
            .try_wait()
            .await?
            .is_some_and(|status| status.success())
        {
            return Err(io::Error::other(
                "descendant completion requires successful child exit",
            ));
        }
        completion.store(true, Ordering::Release);
        Ok(())
    }

    async fn collect_output(&self, limit: Option<usize>) -> io::Result<Output> {
        async fn read_pipe<R: AsyncRead + Unpin>(
            pipe: Option<R>,
            limit: Option<usize>,
        ) -> io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                if let Some(limit) = limit {
                    let capacity = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
                    pipe.take(capacity).read_to_end(&mut bytes).await?;
                    if bytes.len() > limit {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "fixture child output exceeds configured bound",
                        ));
                    }
                } else {
                    pipe.read_to_end(&mut bytes).await?;
                }
            }
            Ok(bytes)
        }

        let mut child = self.child.lock().await;
        // Claim only after obtaining the same lock that protects the pipes.
        // Once either stream is taken, even a cancelled or failed read cannot
        // be retried truthfully: its prefix may already have been discarded.
        if self.output_claimed.swap(true, Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "fixture child output collection already attempted",
            ));
        }
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        drop(child.stdin.take());
        // Pipe readers and the observer must not own the process mutex
        // while pending: the supervisor still needs to terminate and reap.
        drop(child);
        let (status, stdout, stderr) = tokio::try_join!(
            self.wait(),
            read_pipe(stdout, limit),
            read_pipe(stderr, limit)
        )?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }
}

/// A completion witness for an opaque runtime with its own lifecycle
/// authority. Dropping it without confirming shutdown is intentionally not
/// success; the database group is retained for recovery.
pub struct PostgresExternalCompletion {
    completed: Arc<AtomicBool>,
}

impl PostgresExternalCompletion {
    /// Consume the witness only after explicit owner shutdown/drain proof.
    pub fn confirm(self) {
        self.completed.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct ChildRegistrations {
    sealed: bool,
    children: Vec<PostgresChild>,
    external: Vec<Arc<AtomicBool>>,
}

#[derive(Clone, Default)]
pub(super) struct ChildRegistry {
    registrations: Arc<Mutex<ChildRegistrations>>,
}

fn sealed_registry_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::BrokenPipe,
        "PostgreSQL fixture child admission is closed",
    )
}

impl ChildRegistry {
    pub(super) fn spawn(&self, command: &mut Command) -> io::Result<PostgresChild> {
        self.spawn_registered(command, None)
    }

    pub(super) fn spawn_with_completion_contract(
        &self,
        command: &mut Command,
    ) -> io::Result<PostgresChild> {
        self.spawn_registered(command, Some(Arc::new(AtomicBool::new(false))))
    }

    fn spawn_registered(
        &self,
        command: &mut Command,
        completion: Option<Arc<AtomicBool>>,
    ) -> io::Result<PostgresChild> {
        // No await between spawn and registration. Cancellation cannot lose a
        // live child. kill_on_drop is only a fallback for runtime shutdown.
        let mut registrations = self.registrations.lock().unwrap();
        if registrations.sealed {
            return Err(sealed_registry_error());
        }
        let child = Arc::new(AsyncMutex::new(command.kill_on_drop(true).spawn()?));
        let output_claimed = Arc::new(AtomicBool::new(false));
        registrations.children.push(PostgresChild {
            child: Arc::clone(&child),
            output_claimed: Arc::clone(&output_claimed),
            completion: completion.clone(),
        });
        Ok(PostgresChild {
            child,
            output_claimed,
            completion,
        })
    }

    pub(super) fn require_external_completion(&self) -> io::Result<PostgresExternalCompletion> {
        let mut registrations = self.registrations.lock().unwrap();
        if registrations.sealed {
            return Err(sealed_registry_error());
        }
        let completed = Arc::new(AtomicBool::new(false));
        registrations.external.push(Arc::clone(&completed));
        Ok(PostgresExternalCompletion { completed })
    }

    pub(super) async fn reap_all(&self) -> Vec<CleanupFailure> {
        // Close both admission paths and take their evidence atomically,
        // before any cancellable termination wait. Escaped clones cannot
        // register work behind the cleanup supervisor's snapshot.
        let (children, external) = {
            let mut registrations = self.registrations.lock().unwrap();
            registrations.sealed = true;
            (
                std::mem::take(&mut registrations.children),
                std::mem::take(&mut registrations.external),
            )
        };
        let mut failures = Vec::new();
        for child in children.into_iter().rev() {
            if let Err(error) = child.terminate().await {
                failures.push(CleanupFailure::ReapChild(error));
            }
            if child
                .completion
                .as_ref()
                .is_some_and(|flag| !flag.load(Ordering::Acquire))
            {
                failures.push(CleanupFailure::UnconfirmedDescendantCompletion);
            }
        }
        failures.extend(external.into_iter().filter_map(|completed| {
            (!completed.load(Ordering::Acquire))
                .then_some(CleanupFailure::UnconfirmedExternalCompletion)
        }));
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
    async fn overflow_preserves_child_ownership_and_completion_contract() {
        let registry = ChildRegistry::default();
        let child = registry
            .spawn_with_completion_contract(
                Command::new("sh")
                    .args(["-c", "printf 123456789; exec sleep 60"])
                    .stdout(Stdio::piped()),
            )
            .unwrap();
        let error = tokio::time::timeout(REAP_TIMEOUT, child.wait_with_output_bounded(8))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            tokio::time::timeout(REAP_TIMEOUT, child.wait_with_output_bounded(8))
                .await
                .unwrap()
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(child.confirm_descendant_completion().await.is_err());
        let failures = registry.reap_all().await;
        assert!(matches!(
            failures.as_slice(),
            [CleanupFailure::UnconfirmedDescendantCompletion]
        ));
        assert!(child.try_wait().await.unwrap().is_some());
    }

    #[tokio::test]
    async fn output_collection_cannot_be_retried_after_success_or_cancellation() {
        let registry = ChildRegistry::default();
        let completed = registry
            .spawn(
                Command::new("sh")
                    .args(["-c", "printf stdout; printf stderr >&2"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .unwrap();
        let result = tokio::time::timeout(REAP_TIMEOUT, completed.wait_with_output_bounded(8))
            .await
            .unwrap()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"stdout");
        assert_eq!(result.stderr, b"stderr");
        assert_eq!(
            completed
                .wait_with_output_bounded(8)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(completed.wait().await.unwrap(), result.status);

        let pending = registry
            .spawn(
                Command::new("sleep")
                    .arg("60")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(50),
                pending.wait_with_output_bounded(8)
            )
            .await
            .is_err()
        );
        assert_eq!(
            tokio::time::timeout(REAP_TIMEOUT, pending.wait_with_output_bounded(8))
                .await
                .unwrap()
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(registry.reap_all().await.is_empty());
        assert!(!pending.wait().await.unwrap().success());
    }

    #[tokio::test]
    async fn external_tree_completion_requires_explicit_success_witness() {
        let registry = ChildRegistry::default();
        let unconfirmed = registry
            .spawn_with_completion_contract(Command::new("sh").args(["-c", "exit 0"]))
            .unwrap();
        assert!(unconfirmed.wait().await.unwrap().success());
        assert!(matches!(
            registry.reap_all().await.as_slice(),
            [CleanupFailure::UnconfirmedDescendantCompletion]
        ));
        let registry = ChildRegistry::default();
        let confirmed = registry
            .spawn_with_completion_contract(
                Command::new("sh")
                    .args(["-c", "printf 12345678"])
                    .stdout(Stdio::piped()),
            )
            .unwrap();
        let output = confirmed.wait_with_output_bounded(8).await.unwrap();
        assert_eq!(output.stdout, b"12345678");
        assert!(output.status.success());
        confirmed.confirm_descendant_completion().await.unwrap();
        assert!(registry.reap_all().await.is_empty());
    }

    #[tokio::test]
    async fn opaque_runtime_requires_explicit_drain_confirmation() {
        let registry = ChildRegistry::default();
        let confirmed = registry.require_external_completion().unwrap();
        confirmed.confirm();
        let unfinished = registry.require_external_completion().unwrap();
        drop(unfinished);
        assert!(matches!(
            registry.reap_all().await.as_slice(),
            [CleanupFailure::UnconfirmedExternalCompletion]
        ));
        let registry = ChildRegistry::default();
        registry.require_external_completion().unwrap().confirm();
        assert!(registry.reap_all().await.is_empty());
    }

    #[tokio::test]
    async fn interactive_pipes_do_not_transfer_child_ownership() {
        use tokio::io::AsyncWriteExt;
        let registry = ChildRegistry::default();
        let child = registry
            .spawn(
                Command::new("sh")
                    .args(["-c", "read line; printf '%s' \"$line\""])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped()),
            )
            .unwrap();
        let process = Arc::clone(&child.child);
        let (mut input, mut output) = child.take_piped_io().await.unwrap();
        assert!(child.take_piped_io().await.is_err());
        input.write_all(b"fixture\n").await.unwrap();
        drop(input);
        let mut bytes = Vec::new();
        tokio::time::timeout(REAP_TIMEOUT, output.read_to_end(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bytes, b"fixture");
        drop(child);
        assert!(registry.reap_all().await.is_empty());
        assert!(process.lock().await.id().is_none());
    }

    #[tokio::test]
    async fn control_only_stdin_preserves_output_pid_and_reaping() {
        use tokio::io::AsyncWriteExt;
        let registry = ChildRegistry::default();
        let child = registry
            .spawn(
                Command::new("sh")
                    .args([
                        "-c",
                        r#"read line; printf '%s' "$line"; printf settled >&2"#,
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .unwrap();
        let pid = child.id().await.unwrap();
        let mut input = child.take_stdin().await.unwrap();
        assert!(child.take_stdin().await.is_err());
        assert!(child.take_piped_io().await.is_err());
        assert_eq!(child.id().await, Some(pid));
        input.write_all(b"fixture\n").await.unwrap();
        drop(input);
        let output = tokio::time::timeout(REAP_TIMEOUT, child.wait_with_output_bounded(64))
            .await
            .unwrap()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"fixture");
        assert_eq!(output.stderr, b"settled");
        assert!(child.id().await.is_none());
        assert!(registry.reap_all().await.is_empty());
    }

    #[tokio::test]
    async fn control_only_stdin_works_with_redirected_stdout_and_cancelled_wait() {
        let registry = ChildRegistry::default();
        let child = registry
            .spawn(
                Command::new("sh")
                    .args(["-c", "read line || :; printf settled >&2"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped()),
            )
            .unwrap();
        let input = child.take_stdin().await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), child.wait())
                .await
                .is_err()
        );
        assert!(child.id().await.is_some());
        drop(input);
        let output = tokio::time::timeout(REAP_TIMEOUT, child.wait_with_output_bounded(64))
            .await
            .unwrap()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"settled");
        assert!(child.id().await.is_none());
        assert!(registry.reap_all().await.is_empty());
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

    #[tokio::test]
    async fn sealed_registry_refuses_late_child_and_external_admission() {
        let registry = ChildRegistry::default();
        let escaped = registry.clone();
        let child = registry.spawn(Command::new("sleep").arg("60")).unwrap();
        registry.require_external_completion().unwrap().confirm();
        assert!(registry.reap_all().await.is_empty());
        assert!(child.id().await.is_none());

        // Use a stopped/short command, not an orphan as a negative control:
        // if admission regresses, explicitly reap it before failing.
        for result in [
            escaped.spawn(Command::new("sh").args(["-c", "exit 0"])),
            escaped.spawn_with_completion_contract(Command::new("sh").args(["-c", "exit 0"])),
        ] {
            match result {
                Err(error) => assert_eq!(error.kind(), io::ErrorKind::BrokenPipe),
                Ok(child) => {
                    child.terminate().await.unwrap();
                    panic!("sealed registry admitted a new process");
                }
            }
        }
        assert!(matches!(escaped.require_external_completion(),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe));
        assert!(escaped.reap_all().await.is_empty());
    }

    #[tokio::test]
    async fn pending_wait_and_output_observers_cannot_block_supervisor_reap() {
        for collect_output in [false, true] {
            let registry = ChildRegistry::default();
            let child = registry
                .spawn(
                    Command::new("sleep")
                        .arg("60")
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped()),
                )
                .unwrap();
            let mut observer = Box::pin(async {
                if collect_output {
                    child
                        .wait_with_output_bounded(16)
                        .await
                        .map(|output| output.status)
                } else {
                    child.wait().await
                }
            });
            // Poll the observer while the long-lived child is running. The
            // future remains pending during supervisor cleanup on purpose.
            tokio::select! {
                biased;
                _ = &mut observer => panic!("child should still be live"),
                () = tokio::task::yield_now() => {}
            }
            let failures = registry.reap_all().await;
            if !failures.is_empty() {
                // Clean up even if the old observer held the mutex throughout
                // the reap timeout. No sleeping test process survives failure.
                drop(observer);
                child.terminate().await.unwrap();
                panic!("pending child observer prevented supervisor reaping");
            }
            let status = tokio::time::timeout(REAP_TIMEOUT, &mut observer)
                .await
                .unwrap()
                .unwrap();
            assert!(!status.success());
            assert!(child.id().await.is_none());
        }
    }

    #[tokio::test]
    async fn wait_closes_owned_stdin_and_unblocks_eof_protocol() {
        let registry = ChildRegistry::default();
        let child = registry
            .spawn(
                Command::new("sh")
                    .args(["-c", "while IFS= read -r line; do :; done; printf settled"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped()),
            )
            .unwrap();
        let status = tokio::time::timeout(REAP_TIMEOUT, child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success());
        let output = child.wait_with_output_bounded(16).await.unwrap();
        assert_eq!(output.stdout, b"settled");
        assert!(output.status.success());
        assert!(registry.reap_all().await.is_empty());
    }
}
