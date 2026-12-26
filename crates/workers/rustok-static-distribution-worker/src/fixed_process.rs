//! Deadline and exact child settlement for the trusted static build programs.
//! A caller owns the command's attempt and effects; this is not a sandbox.

use std::{
    process::{Command, ExitStatus},
    time::Duration,
};

#[derive(Debug)]
pub(crate) enum FixedCommandOutcome {
    Succeeded,
    Failed(ExitStatus),
    TimedOut,
}

pub(crate) fn validate_process_host() -> Result<(), String> {
    if cfg!(target_os = "linux") {
        Ok(())
    } else {
        Err("static build execution requires Linux process-group observation".into())
    }
}

pub(crate) async fn run_fixed_command(
    command: &mut Command,
    budget: Duration,
) -> Result<FixedCommandOutcome, String> {
    run_fixed_command_inner(command, budget, None)
        .await
        .map(|(outcome, _)| outcome)
}

/// Capture a bounded stdout transcript while driving the same owned child and
/// deadline. On overflow or read failure, terminate the exact process group.
pub(crate) async fn run_fixed_command_with_stdout(
    command: &mut Command,
    budget: Duration,
    max_stdout: u64,
) -> Result<(FixedCommandOutcome, Vec<u8>), String> {
    if max_stdout == 0 || max_stdout == u64::MAX {
        return Err("invalid fixed command stdout bound".into());
    }
    command.stdout(std::process::Stdio::piped());
    run_fixed_command_inner(command, budget, Some(max_stdout)).await
}

async fn run_fixed_command_inner(
    command: &mut Command,
    budget: Duration,
    capture: Option<u64>,
) -> Result<(FixedCommandOutcome, Vec<u8>), String> {
    validate_process_host()?;
    #[cfg(any(unix, windows))]
    {
        use rustok_runtime::native_process::OwnedNativeChild;
        use tokio::{
            io::AsyncReadExt,
            time::{Instant, timeout_at},
        };

        let deadline = Instant::now()
            .checked_add(budget)
            .ok_or_else(|| "command deadline exceeds clock range".to_string())?;
        if Instant::now() >= deadline {
            return Err("command deadline elapsed before launch".into());
        }
        let mut child = timeout_at(deadline, OwnedNativeChild::spawn(command))
            .await
            .map_err(|_| "command launch deadline elapsed; settlement unconfirmed".to_string())?
            .map_err(|error| error.to_string())?;
        let mut stdout = Vec::new();
        let failure = match timeout_at(deadline, async {
            if let Some(limit) = capture {
                child
                    .take_stdout()
                    .ok_or_else(|| std::io::Error::other("fixed command stdout missing"))?
                    .take(limit + 1)
                    .read_to_end(&mut stdout)
                    .await?;
                if stdout.len() as u64 > limit {
                    return Err(std::io::Error::other("fixed command stdout exceeds bound"));
                }
            }
            child.wait().await
        })
        .await
        {
            Ok(Ok(status)) => {
                // The ready branch can win a timeout poll after the deadline.
                if Instant::now() >= deadline {
                    return Ok((FixedCommandOutcome::TimedOut, Vec::new()));
                }
                if status.code().is_none() {
                    return Err(format!("command terminated by signal: {status}"));
                }
                return Ok((
                    if status.success() {
                        FixedCommandOutcome::Succeeded
                    } else {
                        FixedCommandOutcome::Failed(status)
                    },
                    stdout,
                ));
            }
            Ok(Err(error)) => Some(error),
            Err(_) => None,
        };

        // The original group stays pinned until the bounded force attempt
        // settles. A failure to observe the group is never a build outcome.
        match (failure, child.terminate().await) {
            (None, Ok(_)) => Ok((FixedCommandOutcome::TimedOut, Vec::new())),
            (Some(error), Ok(_)) => Err(format!(
                "command settlement failed ({error}); forced stop observed"
            )),
            (Some(error), Err(stop)) => Err(format!(
                "command settlement failed ({error}); forced stop unconfirmed ({stop})"
            )),
            (None, Err(stop)) => Err(format!(
                "command deadline elapsed; forced stop unconfirmed ({stop})"
            )),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        // The host check above refuses execution on platforms without
        // cooperative group membership observation.
        let _ = (command, budget, capture);
        Err("static build execution requires Linux".into())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Stdio;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    #[tokio::test]
    async fn native_build_evidence_stdout_is_bounded_and_child_settled() {
        let (status, bytes) =
            run_fixed_command_with_stdout(&mut shell("printf abc"), Duration::from_secs(3), 3)
                .await
                .unwrap();
        assert!(matches!(status, FixedCommandOutcome::Succeeded));
        assert_eq!(bytes, b"abc");
        let dir = tempfile::tempdir().unwrap();
        let mut overflow = shell("printf abcd; sleep 2; touch late");
        overflow.current_dir(dir.path());
        let error = run_fixed_command_with_stdout(&mut overflow, Duration::from_secs(3), 3)
            .await
            .unwrap_err();
        assert!(error.contains("stdout exceeds bound"), "{error}");
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert!(!dir.path().join("late").exists());
    }

    #[tokio::test]
    async fn ordinary_exit_and_signal_are_distinct() {
        assert!(matches!(
            run_fixed_command(&mut shell("exit 0"), Duration::from_secs(3)).await,
            Ok(FixedCommandOutcome::Succeeded)
        ));
        assert!(
            matches!(run_fixed_command(&mut shell("exit 7"), Duration::from_secs(3)).await,
            Ok(FixedCommandOutcome::Failed(status)) if status.code() == Some(7))
        );
        assert!(
            run_fixed_command(&mut shell("kill -TERM $$"), Duration::from_secs(3))
                .await
                .unwrap_err()
                .contains("signal")
        );
    }

    #[tokio::test]
    async fn zero_budget_never_starts_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = shell("touch started");
        command.current_dir(dir.path());
        assert!(
            run_fixed_command(&mut command, Duration::ZERO)
                .await
                .is_err()
        );
        assert!(!dir.path().join("started").exists());
    }

    #[tokio::test]
    async fn timeout_and_residual_group_are_not_success() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = shell("sleep 2; touch late");
        command.current_dir(dir.path());
        assert!(matches!(
            run_fixed_command(&mut command, Duration::from_millis(500)).await,
            Ok(FixedCommandOutcome::TimedOut)
        ));
        let mut residual = shell("(sleep 2; touch residual) & exit 0");
        residual.current_dir(dir.path());
        let error = run_fixed_command(&mut residual, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(error.contains("executing process-group members"), "{error}");
        assert!(error.contains("forced stop observed"), "{error}");
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert!(!dir.path().join("late").exists());
        assert!(!dir.path().join("residual").exists());
    }
}
