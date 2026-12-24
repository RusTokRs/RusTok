//! Fixed local launcher/tool lifecycle. OCI provider quiescence is a separate
//! deployment proof; this helper only owns the exact Linux process group.
use std::{
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

use rustok_runtime::native_process::OwnedNativeChild;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    time::{Instant, timeout_at},
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum ProcessError {
    #[error("build subprocess exceeded its time or aggregate output limit")]
    ResourceLimit,
    #[error("{0}")]
    Unavailable(&'static str),
}

pub(crate) struct ProcessOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
}

pub(crate) async fn run_process(
    command: &mut Command,
    input: Option<&[u8]>,
    deadline: Instant,
    output_limit: u64,
) -> Result<ProcessOutput, ProcessError> {
    if !cfg!(target_os = "linux") {
        return Err(ProcessError::Unavailable("build subprocess requires Linux"));
    }
    if Instant::now() >= deadline || output_limit == 0 {
        return Err(ProcessError::ResourceLimit);
    }
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = timeout_at(deadline, OwnedNativeChild::spawn_with_stderr(command))
        .await
        .map_err(|_| ProcessError::Unavailable("subprocess launch settlement unconfirmed"))?
        .map_err(|_| ProcessError::Unavailable("subprocess could not start or settle"))?;
    let result = async {
        let stdin = child.take_stdin();
        let stdout = child
            .take_stdout()
            .ok_or(ProcessError::Unavailable("subprocess stdout unavailable"))?;
        let stderr = child
            .take_stderr()
            .ok_or(ProcessError::Unavailable("subprocess stderr unavailable"))?;
        let consumed = AtomicU64::new(0);
        let write = async {
            if let Some(input) = input {
                let mut stdin =
                    stdin.ok_or(ProcessError::Unavailable("subprocess stdin unavailable"))?;
                stdin
                    .write_all(input)
                    .await
                    .map_err(|_| ProcessError::Unavailable("subprocess request write failed"))?;
                // EOF is part of the exact request framing.
                drop(stdin);
            }
            Ok(())
        };
        let observe = async {
            child
                .observe_exit()
                .await
                .map_err(|_| ProcessError::Unavailable("subprocess exit observation failed"))
        };
        // No detached reader is left behind. A child that writes before
        // reading stdin and a descendant that retains a pipe both share the
        // original deadline. Never reap the leader before joined observation.
        let ((), stdout, _, ()) = timeout_at(deadline, async {
            tokio::try_join!(
                write,
                read_output(stdout, &consumed, output_limit, true),
                read_output(stderr, &consumed, output_limit, false),
                observe
            )
        })
        .await
        .map_err(|_| ProcessError::ResourceLimit)??;
        let status = timeout_at(deadline, child.wait())
            .await
            .map_err(|_| ProcessError::ResourceLimit)?
            .map_err(|_| ProcessError::Unavailable("subprocess settlement unconfirmed"))?;
        if status.code().is_none() {
            return Err(ProcessError::Unavailable("subprocess terminated by signal"));
        }
        if Instant::now() >= deadline {
            return Err(ProcessError::Unavailable(
                "subprocess settled after deadline",
            ));
        }
        Ok(ProcessOutput { status, stdout })
    }
    .await;
    if result.is_err() && child.terminate().await.is_err() {
        // An uncertain stop cannot certify a terminal resource-limit result.
        return Err(ProcessError::Unavailable(
            "subprocess forced settlement unconfirmed",
        ));
    }
    result
}

async fn read_output(
    mut reader: impl AsyncRead + Unpin,
    consumed: &AtomicU64,
    limit: u64,
    retain: bool,
) -> Result<Vec<u8>, ProcessError> {
    let mut result = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader
            .read(&mut buffer)
            .await
            .map_err(|_| ProcessError::Unavailable("subprocess output read failed"))?;
        if count == 0 {
            return Ok(result);
        }
        consumed
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
                previous
                    .checked_add(count as u64)
                    .filter(|total| *total <= limit)
            })
            .map_err(|_| ProcessError::ResourceLimit)?;
        if retain {
            result.extend_from_slice(&buffer[..count]);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn command(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn deadline() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[tokio::test]
    async fn stdin_and_both_pipes_share_one_deadline() {
        let mut command = command("head -c 131072 /dev/zero; cat >/dev/null; printf done >&2");
        let output = run_process(&mut command, Some(&vec![0; 131072]), deadline(), 131076)
            .await
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 131072);
        assert!(output.stdout.iter().all(|byte| *byte == 0));

        let mut command = self::command("sleep 10");
        let result = run_process(
            &mut command,
            Some(&vec![0; 131072]),
            Instant::now() + Duration::from_millis(150),
            1024,
        )
        .await;
        assert!(matches!(result, Err(ProcessError::ResourceLimit)));
    }

    #[tokio::test]
    async fn stderr_counts_towards_the_budget_but_is_not_returned() {
        let mut command = command("printf 1234; printf 5678 >&2");
        let output = run_process(&mut command, None, deadline(), 8)
            .await
            .unwrap();
        assert_eq!(output.stdout, b"1234");
        let mut command = self::command("printf 1234; printf 56789 >&2; sleep 10");
        assert!(matches!(
            run_process(&mut command, None, deadline(), 8).await,
            Err(ProcessError::ResourceLimit)
        ));
    }

    #[tokio::test]
    async fn live_residual_group_cannot_certify_success() {
        let mut command = command("(sleep 10) & printf receipt; exit 0");
        assert!(matches!(
            run_process(&mut command, None, deadline(), 1024).await,
            Err(ProcessError::Unavailable(_))
        ));
        let mut command = self::command("exit 7");
        let output = run_process(&mut command, None, deadline(), 1024)
            .await
            .unwrap();
        assert_eq!(output.status.code(), Some(7));
    }

    #[tokio::test]
    async fn cancelled_call_stops_original_group_without_detached_readers() {
        let root =
            std::env::temp_dir().join(format!("rustok-build-process-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let mut command = command("touch started; sleep 1; touch late");
        command.current_dir(&root);
        let mut pending = Box::pin(run_process(&mut command, None, deadline(), 1024));
        tokio::select! {
            result = &mut pending => panic!("fixture exited early: {}", result.is_ok()),
            result = tokio::time::timeout(Duration::from_secs(3), async {
                while !root.join("started").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.unwrap(),
        }
        drop(pending);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(!root.join("late").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
