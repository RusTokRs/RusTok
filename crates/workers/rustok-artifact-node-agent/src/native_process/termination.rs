//! Explicit, bounded settlement of an owned direct child. Termination is
//! not clean-drain evidence, and does not prove descendant/provider quiescence.

use std::{io, process::ExitStatus, time::Duration};
use tokio::{process::Child, time::timeout};

const FORCE_STOP_LIMIT: Duration = Duration::from_secs(3);

/// Never signal a numeric PID: the retained child handle is the authority.
/// A reaped child needs no signal; a failed status read is not proof of exit.
pub(crate) async fn terminate_owned_child(child: &mut Child) -> io::Result<ExitStatus> {
    drop(child.stdin.take());
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    if let Err(error) = child.start_kill() {
        // The child can exit naturally between try_wait and start_kill.
        return child.try_wait()?.ok_or(error);
    }
    timeout(FORCE_STOP_LIMIT, child.wait())
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "owned child reap timed out"))?
}

/// Preserve the failure even if forced cleanup happens to observe exit code
/// zero. Callers must not release a launch fence or author a clean receipt
/// based on this fallback.
pub(crate) async fn terminate_after_failure(child: &mut Child, reason: String) -> String {
    match terminate_owned_child(child).await {
        Ok(_) => {
            format!("{reason}; owned process exit confirmed after failure; local fence retained")
        }
        Err(error) => {
            tracing::warn!(kind = ?error.kind(), "owned native process termination unconfirmed");
            format!("{reason}; owned process termination unconfirmed; local fence retained")
        }
    }
}

/// The caller has already requested authorized EOF. A timeout or wait
/// failure performs bounded forced cleanup but still returns an error.
pub(crate) async fn confirm_clean_exit(
    child: &mut Child,
    limit: Duration,
    context: &str,
) -> Result<(), String> {
    match timeout(limit, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(_)) => Err(format!(
            "{context} did not exit cleanly; local fence retained"
        )),
        Ok(Err(_)) => {
            Err(terminate_after_failure(child, format!("could not confirm {context} exit")).await)
        }
        Err(_) => Err(terminate_after_failure(
            child,
            format!("{context} exit exceeded its drain deadline"),
        )
        .await),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tokio::process::Command;

    #[tokio::test]
    async fn blocked_eof_is_forcibly_reaped_but_not_clean_evidence() {
        let mut child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        drop(child.stdin.take());
        let error = confirm_clean_exit(&mut child, Duration::from_millis(20), "fixture")
            .await
            .unwrap_err();
        assert!(error.contains("exit confirmed after failure"), "{error}");
        assert!(!child.try_wait().unwrap().unwrap().success());
        assert!(child.id().is_none());
        // A completed child handle records reaping, not merely signalling.
    }

    #[tokio::test]
    async fn clean_nonzero_and_previously_reaped_children_remain_distinct() {
        for code in [0, 7] {
            let mut child = Command::new("/bin/sh")
                .args(["-c", &format!("exit {code}")])
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let result = confirm_clean_exit(&mut child, Duration::from_secs(2), "fixture").await;
            assert_eq!(result.is_ok(), code == 0);
            assert_eq!(
                terminate_owned_child(&mut child).await.unwrap().code(),
                Some(code)
            );
        }
    }
}
