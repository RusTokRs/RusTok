//! Bounded local authoring execution. Output is developer feedback only;
//! this path never grants release admission or trusted build evidence.

use rustok_cli_core::CliCoreResult;
use std::{process::Command, time::Duration};

#[cfg(any(unix, windows))]
mod supported {
    use super::*;
    use crate::{bounded_process_text, command_failed};
    use rustok_runtime::native_process::OwnedNativeChild;
    use std::{
        io,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tokio::{
        io::{AsyncRead, AsyncReadExt},
        time::{Instant, timeout_at},
    };

    fn deadline_error(stage: &str) -> rustok_cli_core::CliCoreError {
        command_failed(format!("Cargo stage `{stage}` timed out"))
    }

    pub(super) async fn run(
        command: &mut Command,
        stage: &str,
        duration: Duration,
        max_output: usize,
    ) -> CliCoreResult<()> {
        let deadline = Instant::now()
            .checked_add(duration)
            .ok_or_else(|| command_failed("invalid Cargo stage timeout"))?;
        if Instant::now() >= deadline {
            return Err(deadline_error(stage));
        }
        // The standard OS child is owned before the async pipes are adapted.
        // A synchronous OS spawn itself cannot be preempted by Tokio; never
        // accept a returned child as a completed stage after the deadline.
        let mut child = timeout_at(deadline, OwnedNativeChild::spawn_with_stderr(command))
            .await
            .map_err(|_| deadline_error(stage))?
            .map_err(command_failed)?;
        let result = timeout_at(deadline, async {
            if Instant::now() >= deadline {
                return Err(deadline_error(stage));
            }
            let stdout = child
                .take_stdout()
                .ok_or_else(|| command_failed("Cargo stdout pipe is unavailable"))?;
            let stderr = child
                .take_stderr()
                .ok_or_else(|| command_failed("Cargo stderr pipe is unavailable"))?;
            let budget = AtomicUsize::new(0);
            // No detached reader tasks or independent timers: an error or
            // the original deadline drops all three observation futures.
            // Crucially, the leader remains unreaped during the pipe join.
            let (stdout, stderr, ()) = tokio::try_join!(
                async {
                    read_cargo_output(stdout, &budget, max_output)
                        .await
                        .map_err(command_failed)
                },
                async {
                    read_cargo_output(stderr, &budget, max_output)
                        .await
                        .map_err(command_failed)
                },
                async { child.observe_exit().await.map_err(command_failed) },
            )?;
            let status = child.wait().await.map_err(command_failed)?;
            if Instant::now() >= deadline {
                return Err(deadline_error(stage));
            }
            if !status.success() {
                let detail = if stderr.is_empty() { &stdout } else { &stderr };
                return Err(command_failed(format!(
                    "Cargo stage `{stage}` failed with {status}: {}",
                    bounded_process_text(detail)
                )));
            }
            Ok(())
        })
        .await;
        let error = match result {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) => error,
            Err(_) => deadline_error(stage),
        };
        // Cleanup has its own short safety bound, not a renewed Cargo
        // stage budget. It still cannot convert failure into success.
        match child.terminate().await {
            Ok(_) => Err(error),
            Err(cleanup) => Err(command_failed(format!(
                "{error}; Cargo process cleanup unconfirmed: {cleanup}"
            ))),
        }
    }

    async fn read_cargo_output<R: AsyncRead + Unpin>(
        mut reader: R,
        budget: &AtomicUsize,
        max_output: usize,
    ) -> io::Result<Vec<u8>> {
        let mut output = Vec::new();
        let mut buffer = [0_u8; 16 * 1024];
        loop {
            let read = reader.read(&mut buffer).await?;
            if read == 0 {
                return Ok(output);
            }
            // Reserve the exact shared byte budget before allocating. A
            // failed or overflowing addition is not recorded as consumption.
            budget
                .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                    used.checked_add(read).filter(|next| *next <= max_output)
                })
                .map_err(|_| io::Error::other("Cargo output exceeded the local authoring limit"))?;
            output.extend_from_slice(&buffer[..read]);
        }
    }
}

pub(super) async fn run(
    command: &mut Command,
    stage: &str,
    duration: Duration,
    max_output: usize,
) -> CliCoreResult<()> {
    #[cfg(any(unix, windows))]
    {
        supported::run(command, stage, duration, max_output).await
    }
    #[cfg(not(any(unix, windows)))]
    {
        drop((command, stage, duration, max_output));
        Err(crate::command_failed(
            "local Cargo execution requires a Unix or Windows host",
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{path::Path, process::Stdio};

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script, "fixture"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    async fn pid_from(path: &Path) -> u32 {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(raw) = tokio::fs::read_to_string(path).await
                    && let Ok(pid) = raw.trim().parse::<u32>()
                {
                    return pid;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fixture process started")
    }

    async fn assert_stopped(pid: u32) {
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                match tokio::fs::read_to_string(format!("/proc/{pid}/stat")).await {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                    Ok(stat)
                        if stat.rsplit_once(") ").is_some_and(|(_, suffix)| {
                            suffix.starts_with("Z ") || suffix.starts_with("X ")
                        }) =>
                    {
                        return;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("fixture process no longer executing");
    }

    #[tokio::test]
    async fn both_output_pipes_share_one_exact_budget() {
        assert!(
            run(
                &mut shell("printf ab; printf cd >&2"),
                "budget",
                Duration::from_secs(3),
                4
            )
            .await
            .is_ok()
        );
        let error = run(
            &mut shell("printf ab; printf cd >&2"),
            "budget",
            Duration::from_secs(3),
            3,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("output exceeded"), "{error}");
    }

    #[tokio::test]
    async fn failed_exit_preserves_bounded_stderr_diagnostic() {
        let error = run(
            &mut shell("printf out; printf problem >&2; exit 7"),
            "test",
            Duration::from_secs(3),
            64,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("problem"));
        assert!(error.to_string().contains("7"));
    }

    #[tokio::test]
    async fn zero_budget_never_starts_command() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("started");
        let mut command = shell("printf started > \"$1\"");
        command.arg(&marker);
        let error = run(&mut command, "zero", Duration::ZERO, 8)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn expected_leader_exit_with_inherited_pipes_is_failure() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("pid");
        let mut command = shell("sleep 60 & echo $! > \"$1\"; printf ok");
        command.arg(&marker);
        let error = run(&mut command, "residual", Duration::from_secs(3), 64)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("executing process-group members"),
            "{error}"
        );
        assert_stopped(pid_from(&marker).await).await;
    }

    #[tokio::test]
    async fn cancellation_stops_owned_group_with_open_pipes() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("pid");
        let mut command = shell("sleep 60 & echo $! > \"$1\"; wait");
        command.arg(&marker);
        let task =
            tokio::spawn(
                async move { run(&mut command, "cancel", Duration::from_secs(30), 64).await },
            );
        let pid = pid_from(&marker).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_stopped(pid).await;
    }

    #[test]
    #[ignore = "subprocess fixture for deadline regression"]
    fn escaped_pipe_fixture() {
        use std::os::unix::process::CommandExt;
        // This bounded test-only descendant intentionally leaves the group
        // and inherits the output pipes. It exits by itself; the owner's
        // group must NOT be used to claim containment of this process.
        let marker = std::env::var_os("RUSTOK_TEST_ESCAPED_PIPE_PID").unwrap();
        let descendant = Command::new("/bin/sleep")
            .arg("4")
            .process_group(0)
            .spawn()
            .unwrap();
        std::fs::write(marker, descendant.id().to_string()).unwrap();
        drop(descendant);
    }

    #[tokio::test]
    async fn deadline_remains_armed_after_leader_exit_with_escaped_pipe_holder() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("escaped");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "cargo_process::tests::escaped_pipe_fixture",
                "--ignored",
                "--nocapture",
            ])
            .env("RUSTOK_TEST_ESCAPED_PIPE_PID", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let began = std::time::Instant::now();
        let error = run(&mut command, "escaped", Duration::from_secs(1), 4096)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error}");
        assert!(began.elapsed() < Duration::from_secs(3));
        let pid = pid_from(&marker).await;
        // Do not signal an independently grouped PID. Let this finite
        // fixture exit naturally, so the regression leaves no live process.
        assert_stopped(pid).await;
    }
}
