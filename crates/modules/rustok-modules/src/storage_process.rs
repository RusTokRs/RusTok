//! Bounded Linux transport for trusted, pinned AWS/Python maintenance tools.
//! The shared host process owner provides local group settlement, not a
//! security sandbox or proof that a remote request stopped. Parent-death
//! stops the direct tool, not its descendants. Independent containment and
//! provider quiescence remain external requirements.

use std::io;
use std::process::Command;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use rustok_runtime::native_process::OwnedNativeChild;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub(super) async fn run(
        mut command: Command,
        input: Option<&[u8]>,
        max_output: usize,
        expected_exit: i32,
    ) -> io::Result<Vec<u8>> {
        let limit = max_output
            .checked_add(1)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or_else(|| io::Error::other("invalid output bound"))?;
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // The shared host owner retains the original standard child before
        // any async adaptation, arms Linux parent-death and group isolation
        // before execution, and handles cancellation without losing the PID.
        let mut child = OwnedNativeChild::spawn(&mut command)
            .await
            .map_err(io::Error::other)?;
        let result = async {
            let stdin = child.take_stdin();
            let stdout = child
                .take_stdout()
                .ok_or_else(|| io::Error::other("missing child stdout"))?;
            // Observe the process concurrently with bounded I/O. A live
            // residual member can keep stdout open after the leader exits;
            // waiting for EOF first would hide that error until the outer
            // deadline. Either I/O or process error cancels the other arm.
            let (output, ()) = tokio::try_join!(
                async {
                    let mut output = Vec::new();
                    tokio::try_join!(
                        async {
                            if let Some(bytes) = input {
                                let mut stdin =
                                    stdin.ok_or_else(|| io::Error::other("missing child stdin"))?;
                                stdin.write_all(bytes).await?;
                                stdin.shutdown().await?;
                            }
                            Ok::<(), io::Error>(())
                        },
                        async {
                            stdout.take(limit).read_to_end(&mut output).await?;
                            if output.len() > max_output {
                                return Err(io::Error::other("maintenance output limit exceeded"));
                            }
                            Ok::<(), io::Error>(())
                        }
                    )?;
                    Ok::<Vec<u8>, io::Error>(output)
                },
                async {
                    // A zero/expected leader exit is not enough: reject
                    // executing group members before reaping.
                    let status = child.wait().await?;
                    if status.code() != Some(expected_exit) {
                        return Err(io::Error::other("unexpected maintenance process status"));
                    }
                    Ok::<(), io::Error>(())
                }
            )?;
            Ok::<Vec<u8>, io::Error>(output)
        }
        .await;
        match result {
            Ok(output) => Ok(output),
            Err(error) => {
                // Reap errors take precedence. Forced cleanup is failure
                // only, even if the original leader already returned the
                // expected status. Never return output as provider evidence.
                child.terminate().await?;
                Err(error)
            }
        }
    }
}

pub(crate) async fn run(
    command: Command,
    input: Option<&[u8]>,
    max_output: usize,
    expected_exit: i32,
) -> io::Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    {
        linux::run(command, input, max_output, expected_exit).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        drop((command, input, max_output, expected_exit));
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Linux maintenance process containment required",
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{path::Path, time::Duration};

    fn shell(script: &str, file: &Path) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .arg("-c")
            .arg(script)
            .arg("fixture")
            .arg(file);
        command
    }

    async fn pid_from(file: &Path) -> u32 {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(raw) = tokio::fs::read_to_string(file).await
                    && let Ok(pid) = raw.trim().parse::<u32>()
                {
                    return pid;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fixture descendant started")
    }

    async fn assert_not_running(pid: u32) {
        // An adopted zombie may persist until the host's reaper runs. It
        // cannot execute; do not conflate that with descendant reaping.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match tokio::fs::read_to_string(format!("/proc/{pid}/stat")).await {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                    Ok(stat)
                        if stat.rsplit_once(") ").is_some_and(|(_, rest)| {
                            rest.starts_with("Z ") || rest.starts_with("X ")
                        }) =>
                    {
                        return;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("fixture descendant stopped");
    }

    #[tokio::test]
    async fn normal_exit_with_background_group_member_is_not_success() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let error = run(
            shell(
                "sleep 60 >/dev/null 2>&1 & echo $! > \"$1\"; printf ok",
                &file,
            ),
            None,
            16,
            0,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("executing process-group members")
        );
        assert_not_running(pid_from(&file).await).await;
    }

    #[tokio::test]
    async fn inherited_stdout_does_not_hide_residual_group_failure() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let error = tokio::time::timeout(
            Duration::from_secs(3),
            run(
                shell("sleep 60 & echo $! > \"$1\"; printf ok", &file),
                None,
                16,
                0,
            ),
        )
        .await
        .expect("leader exit observed despite inherited stdout")
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("executing process-group members")
        );
        assert_not_running(pid_from(&file).await).await;
    }

    #[tokio::test]
    async fn cancellation_stops_entire_group() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let command = shell(
            "echo $$ > \"$1.leader\"; sleep 60 & echo $! > \"$1\"; wait",
            &file,
        );
        let task = tokio::spawn(async move { run(command, None, 16, 0).await });
        let pid = pid_from(&file).await;
        let leader = pid_from(&dir.path().join("pid.leader")).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_not_running(pid).await;
        // Unlike an adopted descendant, the original leader is our child
        // and the shared prestarted reaper must actually consume its exit.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match tokio::fs::metadata(format!("/proc/{leader}")).await {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                    Err(error) => panic!("child metadata read failed: {error}"),
                    Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("original maintenance child reaped");
    }

    #[tokio::test]
    async fn oversized_output_cancels_blocked_input_and_stops_group() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let command = shell("sleep 60 & echo $! > \"$1\"; printf 123456789; wait", &file);
        let bytes = vec![b'x'; 1024 * 1024];
        let result = tokio::time::timeout(Duration::from_secs(5), run(command, Some(&bytes), 8, 0))
            .await
            .expect("bounded response");
        assert!(result.is_err());
        assert_not_running(pid_from(&file).await).await;
    }

    #[tokio::test]
    async fn exact_exit_status_and_bounded_input_output() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("unused");
        assert_eq!(
            run(shell("cat; exit 2", &file), Some(b"abc"), 3, 2)
                .await
                .unwrap(),
            b"abc"
        );
        assert!(run(shell("exit 2", &file), None, 3, 0).await.is_err());
    }
}
