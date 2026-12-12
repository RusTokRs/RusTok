//! Bounded Linux transport for trusted, pinned AWS/Python maintenance tools.
//! Process groups are local containment, not a security sandbox or proof that
//! a remote request stopped. A deployment must exclude group escape, abrupt
//! owner death and independent child reapers, and verify provider quiescence.

use std::io;
use tokio::process::Command;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{mem::MaybeUninit, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        process::Child,
    };

    const POLL: Duration = Duration::from_millis(10);
    const REAP_TIMEOUT: Duration = Duration::from_secs(5);

    /// The leader remains an unreaped child while this guard is armed.
    /// Never signal a numeric group ID after reaping its original leader.
    struct Group {
        child: Child,
        pid: libc::pid_t,
        armed: bool,
    }

    impl Group {
        fn spawn(mut command: Command, input: bool) -> io::Result<Self> {
            let child = command
                .process_group(0)
                .stdin(if input { Stdio::piped() } else { Stdio::null() })
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            let pid = child
                .id()
                .and_then(|id| libc::pid_t::try_from(id).ok())
                .filter(|id| *id > 1)
                .ok_or_else(|| io::Error::other("invalid child process identity"))?;
            Ok(Self {
                child,
                pid,
                armed: true,
            })
        }

        // WNOWAIT is essential: waiting through Tokio first would free the
        // group leader PID, allowing it to be reused before group signaling.
        fn exited_without_reaping(&self) -> io::Result<bool> {
            loop {
                let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
                // SAFETY: valid child PID, initialized writable siginfo_t
                // storage, and WNOWAIT leaves the child waitable.
                let result = unsafe {
                    libc::waitid(
                        libc::P_PID,
                        self.pid as libc::id_t,
                        info.as_mut_ptr(),
                        libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                    )
                };
                if result == 0 {
                    // SAFETY: waitid succeeded; zero initialization covers
                    // implementations returning no event without writing it.
                    let info = unsafe { info.assume_init() };
                    // SAFETY: waitid reports the child PID in si_pid.
                    return Ok(unsafe { info.si_pid() } != 0);
                }
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }

        fn stop_group(&mut self) -> io::Result<()> {
            if !self.armed {
                return Ok(());
            }
            // Confirm the child is still ours before any numeric-PGID signal.
            // On unexpected waitid failure, do not risk signaling a reused ID.
            self.exited_without_reaping()?;
            loop {
                // SAFETY: negative nonzero PID names only the new group;
                // the unreaped leader pins its identity in this process.
                let result = unsafe { libc::kill(-self.pid, libc::SIGKILL) };
                if result == 0 {
                    self.armed = false;
                    return Ok(());
                }
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ESRCH) {
                    self.armed = false;
                    return Ok(());
                }
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }

        async fn reap(&mut self) -> io::Result<std::process::ExitStatus> {
            self.stop_group()?;
            // No group signal is attempted after entering child.wait().
            tokio::time::timeout(REAP_TIMEOUT, self.child.wait())
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "child reap timed out"))?
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            // Synchronous signal even when the caller future is cancelled.
            // Tokio's kill_on_drop is a direct-child fallback and its orphan
            // reaper is best effort; a dropped future cannot await reaping.
            if self.armed && self.stop_group().is_err() {
                tracing::warn!("maintenance subprocess group termination unconfirmed");
            }
        }
    }

    pub(super) async fn run(
        command: Command,
        input: Option<&[u8]>,
        max_output: usize,
        expected_exit: i32,
    ) -> io::Result<Vec<u8>> {
        let limit = max_output
            .checked_add(1)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or_else(|| io::Error::other("invalid output bound"))?;
        let mut group = Group::spawn(command, input.is_some())?;
        let result = async {
            let stdin = group.child.stdin.take();
            let stdout = group
                .child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing child stdout"))?;
            let mut output = Vec::new();
            // Check the read limit inside the joined future so an oversized
            // response cancels a concurrent blocked stdin writer immediately.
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
            while !group.exited_without_reaping()? {
                tokio::time::sleep(POLL).await;
            }
            Ok::<Vec<u8>, io::Error>(output)
        }
        .await;
        // Also stop residual group members on an otherwise successful exit.
        // Reap errors take precedence: a partial cleanup is never success.
        let status = group.reap().await?;
        let output = result?;
        if status.code() != Some(expected_exit) {
            return Err(io::Error::other("unexpected maintenance process status"));
        }
        Ok(output)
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
                if let Ok(raw) = tokio::fs::read_to_string(file).await {
                    if let Ok(pid) = raw.trim().parse::<u32>() {
                        return pid;
                    }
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
    async fn normal_exit_stops_background_group_member() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let output = run(
            shell(
                "sleep 60 >/dev/null 2>&1 & echo $! > \"$1\"; printf ok",
                &file,
            ),
            None,
            16,
            0,
        )
        .await
        .unwrap();
        assert_eq!(output, b"ok");
        assert_not_running(pid_from(&file).await).await;
    }

    #[tokio::test]
    async fn cancellation_stops_entire_group() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let command = shell("sleep 60 & echo $! > \"$1\"; wait", &file);
        let task = tokio::spawn(async move { run(command, None, 16, 0).await });
        let pid = pid_from(&file).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_not_running(pid).await;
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
