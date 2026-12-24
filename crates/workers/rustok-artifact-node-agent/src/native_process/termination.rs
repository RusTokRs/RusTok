//! Explicit, bounded settlement of an owned direct child. Termination is
//! not clean-drain evidence, and does not prove descendant/provider quiescence.

use super::OwnedNativeChild;
use std::{io, process::ExitStatus, time::Duration};
use tokio::time::timeout;

pub(crate) async fn terminate_owned_child(child: &mut OwnedNativeChild) -> io::Result<ExitStatus> {
    child.terminate().await
}

/// Preserve the failure even if forced cleanup happens to observe exit code
/// zero. Callers must not release a launch fence or author a clean receipt
/// based on this fallback.
pub(crate) async fn terminate_after_failure(
    child: &mut OwnedNativeChild,
    reason: String,
) -> String {
    terminate_after_failure_inner(child, reason, false).await
}

/// Only the first-install Core process uses the classified startup exit codes.
/// The marker is diagnostic; forced or nonzero exit never grants admission.
pub(crate) async fn terminate_after_managed_core_failure(
    child: &mut OwnedNativeChild,
    reason: String,
) -> String {
    terminate_after_failure_inner(child, reason, true).await
}

async fn terminate_after_failure_inner(
    child: &mut OwnedNativeChild,
    reason: String,
    managed_core: bool,
) -> String {
    match terminate_owned_child(child).await {
        Ok(status) => {
            let stage = if managed_core {
                status
                    .code()
                    .and_then(rustok_runtime::ManagedCoreStartupStage::from_exit_code)
                    .map(|stage| format!("; managed Core last startup stage: {stage}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            format!(
                "{reason}; owned process exit confirmed after failure ({status}){stage}; local fence retained"
            )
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
    child: &mut OwnedNativeChild,
    limit: Duration,
    context: &str,
) -> Result<(), String> {
    match timeout(limit, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(_)) => Err(format!(
            "{context} did not exit cleanly; local fence retained"
        )),
        Ok(Err(error)) => Err(terminate_after_failure(
            child,
            format!("could not confirm {context} exit: {error}"),
        )
        .await),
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
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    use tokio::process::Command as TokioCommand;

    #[tokio::test]
    async fn blocked_eof_is_forcibly_reaped_but_not_clean_evidence() {
        let mut child = OwnedNativeChild::spawn(
            Command::new("/bin/sleep")
                .process_group(0)
                .arg("60")
                .stdin(Stdio::piped()),
        )
        .await
        .unwrap();
        drop(child.take_stdin());
        let error = confirm_clean_exit(&mut child, Duration::from_millis(20), "fixture")
            .await
            .unwrap_err();
        assert!(error.contains("exit confirmed after failure"), "{error}");
        assert!(!terminate_owned_child(&mut child).await.unwrap().success());
        assert!(child.id().is_none());
        // A completed child handle records reaping, not merely signalling.
    }

    #[tokio::test]
    async fn clean_nonzero_and_previously_reaped_children_remain_distinct() {
        for code in [0, 7, 29] {
            let mut child = OwnedNativeChild::spawn(
                Command::new("/bin/sh")
                    .process_group(0)
                    .args(["-c", &format!("exit {code}")]),
            )
            .await
            .unwrap();
            let result = confirm_clean_exit(&mut child, Duration::from_secs(2), "fixture").await;
            assert_eq!(result.is_ok(), code == 0);
            let status = terminate_owned_child(&mut child).await.unwrap();
            assert_eq!(status.code(), Some(code));
            let failure = terminate_after_failure(&mut child, "fixture".into()).await;
            assert!(failure.contains(&format!("({status})")), "{failure}");
            assert!(failure.ends_with("local fence retained"), "{failure}");
            assert!(!failure.contains("startup stage"), "{failure}");
            let managed = terminate_after_managed_core_failure(&mut child, "fixture".into()).await;
            assert_eq!(
                managed.contains("managed Core last startup stage: runtime_context"),
                code == 29,
                "{managed}"
            );
            assert!(managed.ends_with("local fence retained"), "{managed}");
        }
    }

    struct Witness(std::path::PathBuf);

    impl Witness {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("rustok-native-group-{}", uuid::Uuid::new_v4())))
        }
    }

    impl Drop for Witness {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_file(&self.0)
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(kind = ?error.kind(), "could not remove native process fixture");
            }
        }
    }

    async fn background(script: &str, witness: &Witness) -> OwnedNativeChild {
        OwnedNativeChild::spawn(
            Command::new("/bin/sh")
                .process_group(0)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .args(["-c", script, "fixture"])
                .arg(&witness.0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .await
        .unwrap()
    }

    async fn witnessed_pid(witness: &Witness) -> u32 {
        timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(raw) = tokio::fs::read_to_string(&witness.0).await
                    && let Ok(pid) = raw.trim().parse::<u32>()
                {
                    return pid;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("owned descendant reached the fixture")
    }

    async fn assert_not_executing(pid: u32) {
        timeout(Duration::from_secs(3), async {
            loop {
                match tokio::fs::read(format!("/proc/{pid}/stat")).await {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                    Ok(stat)
                        if stat.windows(2).rposition(|pair| pair == b") ").is_some_and(
                            |index| matches!(stat.get(index + 2), Some(b'Z' | b'X' | b'x')),
                        ) =>
                    {
                        return;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("owned group member stopped executing")
    }

    #[tokio::test]
    async fn successful_leader_with_residual_group_member_is_not_clean() {
        let witness = Witness::new();
        let mut child = background(r#"sleep 60 & echo $! > "$1"; exit 0"#, &witness).await;
        let descendant = witnessed_pid(&witness).await;
        let neighbor_witness = Witness::new();
        let mut neighbor =
            background(r#"sleep 60 & echo $! > "$1"; wait"#, &neighbor_witness).await;
        let neighbor_pid = witnessed_pid(&neighbor_witness).await;
        let error = confirm_clean_exit(&mut child, Duration::from_secs(3), "fixture")
            .await
            .unwrap_err();
        assert!(error.contains("executing process-group members"), "{error}");
        assert!(error.contains("exit confirmed after failure"), "{error}");
        assert!(child.id().is_none());
        assert!(
            child.wait().await.is_err(),
            "forced group cleanup cannot become a clean wait"
        );
        assert_not_executing(descendant).await;
        assert!(
            neighbor.is_running().unwrap(),
            "different owned group must not be signaled"
        );
        terminate_owned_child(&mut neighbor).await.unwrap();
        assert_not_executing(neighbor_pid).await;
    }

    #[tokio::test]
    async fn independent_watchdog_signals_retained_group_without_owner_polling() {
        let witness = Witness::new();
        let mut child = background(r#"sleep 60 & echo $! > "$1"; wait"#, &witness).await;
        let leader = child.id().unwrap();
        let descendant = witnessed_pid(&witness).await;
        let neighbor_witness = Witness::new();
        let mut neighbor =
            background(r#"sleep 60 & echo $! > "$1"; wait"#, &neighbor_witness).await;
        let neighbor_pid = witnessed_pid(&neighbor_witness).await;
        let eof = child.stop_handle().watchdog(Duration::from_millis(100));
        drop(eof);
        // Owner never polls its process handle or performs cleanup here.
        assert_not_executing(leader).await;
        assert_not_executing(descendant).await;
        assert!(neighbor.is_running().unwrap());
        assert!(
            child.wait().await.is_err(),
            "watchdog force must not become clean evidence"
        );
        assert!(!terminate_owned_child(&mut child).await.unwrap().success());
        assert!(child.id().is_none());
        terminate_owned_child(&mut neighbor).await.unwrap();
        assert_not_executing(neighbor_pid).await;
    }

    #[tokio::test]
    async fn delayed_watchdog_poll_does_not_restart_the_grace_period() {
        let mut child =
            OwnedNativeChild::spawn(Command::new("/bin/sleep").process_group(0).arg("60"))
                .await
                .unwrap();
        let leader = child.id().unwrap();
        let eof = child.stop_handle().watchdog(Duration::from_secs(1));
        drop(eof);
        // Deliberately stall the current-thread test runtime before the
        // watchdog's first poll; after resuming, the grace has elapsed.
        std::thread::sleep(Duration::from_millis(1100));
        timeout(Duration::from_millis(500), assert_not_executing(leader))
            .await
            .unwrap();
        assert!(child.wait().await.is_err());
        terminate_owned_child(&mut child).await.unwrap();
    }

    #[tokio::test]
    async fn watchdog_cannot_signal_or_change_clean_status_after_owner_reap() {
        let mut child = OwnedNativeChild::spawn(
            Command::new("/bin/sh")
                .process_group(0)
                .args(["-c", "exit 0"]),
        )
        .await
        .unwrap();
        let eof = child.stop_handle().watchdog(Duration::from_millis(150));
        let status = child.wait().await.unwrap();
        assert!(status.success());
        drop(eof);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(child.wait().await.unwrap().success());
        assert!(child.id().is_none());
    }

    #[tokio::test]
    async fn forced_zero_exit_cannot_become_clean_evidence() {
        let witness = Witness::new();
        let mut child = background(r#"sleep 60 & echo $! > "$1"; exit 0"#, &witness).await;
        let descendant = witnessed_pid(&witness).await;
        let leader = child.id().unwrap();
        assert_not_executing(leader).await;
        let eof = child.stop_handle().watchdog(Duration::from_millis(50));
        drop(eof);
        assert_not_executing(descendant).await;
        // The leader's exit code is genuinely zero, but the group was forced.
        assert!(child.wait().await.is_err());
        assert!(terminate_owned_child(&mut child).await.unwrap().success());
    }

    #[tokio::test]
    async fn cancellation_signals_own_group_before_leader_reaping() {
        let witness = Witness::new();
        let child = background(r#"sleep 60 & echo $! > "$1"; wait"#, &witness).await;
        let descendant = witnessed_pid(&witness).await;
        drop(child);
        assert_not_executing(descendant).await;
    }

    #[tokio::test]
    async fn foreign_process_group_is_never_signaled() {
        let mut child = TokioCommand::new("/bin/sleep")
            .arg("60")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        assert!(super::super::validate_drain_child(&child).is_err());
        assert!(super::super::terminate_raw_child(&mut child).await.is_err());
        assert!(child.try_wait().unwrap().is_none());
        // Fixture-only cleanup via the exact direct child handle.
        child.kill().await.unwrap();
    }
    #[tokio::test]
    async fn raw_reaped_leader_does_not_claim_group_cleanup() {
        let raw = TokioCommand::new("/bin/sh")
            .process_group(0)
            .args(["-c", "exit 0"])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut raw = raw;
        // The raw child cannot establish a group signal capability after reap.
        assert!(raw.wait().await.unwrap().success());
        assert!(super::super::validate_drain_child(&raw).is_err());
        assert!(super::super::terminate_raw_child(&mut raw).await.is_err());
    }
}
