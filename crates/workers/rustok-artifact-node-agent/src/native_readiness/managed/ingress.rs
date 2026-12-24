//! Shared narrow single-host ingress forwarder. The caller owns authority.
use super::ListeningSocket;
use crate::native_readiness::platform;
use std::{net::Ipv4Addr, path::PathBuf, time::Duration};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::{Instant, sleep_until, timeout},
};

const INGRESS_LIMIT: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// A local ingress always has a bounded owner-derived window; withdrawal is terminal.
#[derive(Clone, Copy, Debug)]
enum IngressWindow {
    Bounded(Instant),
    Withdrawn,
}

impl IngressWindow {
    fn live(self) -> bool {
        match self {
            Self::Bounded(until) => Instant::now() < until,
            Self::Withdrawn => false,
        }
    }
}

/// Each connection independently reacts to withdrawal/expiry, including
/// while it is verifying the listener or waiting for upstream IO.
async fn wait_for_withdrawal(window: &mut watch::Receiver<IngressWindow>) {
    loop {
        let current = *window.borrow_and_update();
        let IngressWindow::Bounded(until) = current else {
            return;
        };
        if Instant::now() >= until {
            return;
        }
        tokio::select! {
            biased;
            changed = window.changed() => {
                if changed.is_err() { return; }
            }
            _ = sleep_until(until) => {}
        }
    }
}

/// Owns the real local ingress. Withdrawal is terminal, closes the
/// listener and joins the connection tasks before reporting completion.
pub(super) struct LocalIngress {
    task: Option<JoinHandle<()>>,
    window: watch::Sender<IngressWindow>,
    close_failed: bool,
}

impl LocalIngress {
    pub(super) fn start(
        listener: TcpListener,
        process: ListeningSocket,
        executable: PathBuf,
        port: u16,
        deadline: Instant,
    ) -> Self {
        let (window, mut receiver) = watch::channel(IngressWindow::Bounded(deadline));
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                if !receiver.borrow().live() {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = wait_for_withdrawal(&mut receiver) => break,
                    _ = connections.join_next(), if !connections.is_empty() => {}
                    accepted = listener.accept(), if connections.len() < INGRESS_LIMIT => {
                        let Ok((mut client, _)) = accepted else { break; };
                        if !receiver.borrow().live() {
                            break;
                        }
                        let executable = executable.clone();
                        let mut connection_window = receiver.clone();
                        connections.spawn(async move {
                            tokio::select! {
                                biased;
                                _ = wait_for_withdrawal(&mut connection_window) => {}
                                _ = async {
                                    let verify = || async {
                                        let image = executable.clone();
                                        timeout(IO_TIMEOUT, tokio::task::spawn_blocking(move || {
                                            platform::listener_identity(process.pid, &image, port)
                                        })).await.ok().and_then(Result::ok).and_then(Result::ok) == Some(process.identity)
                                    };
                                    if !verify().await { return; }
                                    let Ok(Ok(mut upstream)) = timeout(IO_TIMEOUT, TcpStream::connect((Ipv4Addr::LOCALHOST, port))).await else { return; };
                                    // The established socket cannot be retargeted. Verify
                                    // both sides of connect before forwarding any bytes.
                                    if verify().await
                                        && let Err(error) = copy_bidirectional(&mut client, &mut upstream).await
                                    {
                                        tracing::debug!(kind = ?error.kind(), "local Core connection ended");
                                    }
                                } => {}
                            }
                        });
                    }
                }
            }
            // Drop the listener before waiting on connection cancellation.
            // An aborted JoinSet's Drop alone does not join its children.
            drop(listener);
            connections.shutdown().await;
        });
        Self {
            task: Some(task),
            window,
            close_failed: false,
        }
    }

    /// Change a still-live bounded window without replacing the listener or
    /// the connections it owns. The supervisor must prove the owner renewal
    /// or handoff before calling this. An elapsed deadline cannot reopen.
    pub(super) fn replace_live_deadline(&self, next: Instant) -> Result<(), String> {
        if !self.is_finished()
            && self.window.send_if_modified(|current| {
                let now = Instant::now();
                if !matches!(*current, IngressWindow::Bounded(until) if now < until) || now >= next
                {
                    return false;
                }
                *current = IngressWindow::Bounded(next);
                true
            })
        {
            Ok(())
        } else {
            Err("native ingress window is no longer live".into())
        }
    }

    pub(super) fn is_finished(&self) -> bool {
        self.task.as_ref().is_none_or(JoinHandle::is_finished) || !self.window.borrow().live()
    }

    pub(super) fn withdraw(&self) {
        self.window
            .send_modify(|window| *window = IngressWindow::Withdrawn);
    }

    /// Cancellation-safe: retain the join handle until it has settled.
    pub(super) async fn close(&mut self) -> Result<(), String> {
        self.withdraw();
        if let Some(task) = self.task.as_mut() {
            let outcome = task.await;
            self.task = None;
            self.close_failed = outcome.is_err();
        }
        if self.close_failed {
            Err("local Core ingress termination was not confirmed".into())
        } else {
            Ok(())
        }
    }
}

impl Drop for LocalIngress {
    fn drop(&mut self) {
        // The task owns the sockets and joins the connection tasks. Sending
        // withdrawal even during cancellation lets it finish cleanup rather
        // than aborting the parent and leaving its children unjoined.
        self.withdraw();
    }
}

#[cfg(test)]
#[tokio::test]
async fn expired_ingress_window_cannot_be_replaced_even_before_the_task_wakes() {
    let (window, mut receiver) = watch::channel(IngressWindow::Bounded(
        Instant::now() - Duration::from_millis(1),
    ));
    let mut bridge = LocalIngress {
        task: Some(tokio::spawn(async move {
            wait_for_withdrawal(&mut receiver).await
        })),
        window,
        close_failed: false,
    };
    assert!(
        bridge
            .replace_live_deadline(Instant::now() + Duration::from_secs(1))
            .is_err()
    );
    bridge.close().await.unwrap();
}

#[cfg(test)]
#[tokio::test]
async fn close_retains_join_after_cancel_and_never_masks_task_failure() {
    let (window, _receiver) = watch::channel(IngressWindow::Bounded(
        Instant::now() + Duration::from_secs(30),
    ));
    let (finish, wait) = tokio::sync::oneshot::channel();
    let mut bridge = LocalIngress {
        task: Some(tokio::spawn(async move {
            wait.await.unwrap();
            panic!("fixture ingress failure");
        })),
        window,
        close_failed: false,
    };
    assert!(
        timeout(Duration::from_millis(10), bridge.close())
            .await
            .is_err()
    );
    assert!(bridge.task.is_some());
    assert!(
        bridge
            .replace_live_deadline(Instant::now() + Duration::from_secs(10))
            .is_err()
    );
    finish.send(()).unwrap();
    assert!(bridge.close().await.is_err());
    assert!(
        bridge.close().await.is_err(),
        "failed cleanup must remain unconfirmed"
    );
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    #[ignore = "launched only as an owned loopback fixture"]
    fn owned_echo_child() {
        let port: u16 = std::env::var("RUSTOK_TEST_OWNED_INGRESS_ECHO")
            .unwrap()
            .parse()
            .unwrap();
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let mut data = [0; 5];
        stream.read_exact(&mut data).unwrap();
        stream.write_all(&data).unwrap();
        let mut final_byte = [0];
        assert_eq!(stream.read(&mut final_byte).unwrap(), 0);
    }

    #[tokio::test]
    async fn bounded_bridge_forwards_to_exact_child_then_withdraws() {
        exercise_withdrawal(false, false).await;
    }

    #[tokio::test]
    async fn explicit_withdrawal_joins_live_forwarding_before_return() {
        exercise_withdrawal(true, false).await;
    }

    #[tokio::test]
    async fn renewed_window_expires_independently_without_supervisor_polling() {
        exercise_withdrawal(false, true).await;
    }

    async fn exercise_withdrawal(explicit_close: bool, renew: bool) {
        let executable = std::env::current_exe().unwrap().canonicalize().unwrap();
        let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut child = tokio::process::Command::new(&executable)
            .args([
                "--exact",
                "native_readiness::managed::ingress::tests::owned_echo_child",
                "--ignored",
            ])
            .env("RUSTOK_TEST_OWNED_INGRESS_ECHO", port.to_string())
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let identity = timeout(Duration::from_secs(5), async {
            loop {
                assert!(child.try_wait().unwrap().is_none());
                if let Ok(identity) = platform::listener_identity(pid, &executable, port) {
                    break identity;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        let entry = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let public = entry.local_addr().unwrap();
        let original_deadline = Instant::now()
            + if explicit_close {
                Duration::from_secs(30)
            } else if renew {
                Duration::from_secs(2)
            } else {
                Duration::from_millis(650)
            };
        let mut ingress = LocalIngress::start(
            entry,
            ListeningSocket { pid, identity },
            executable,
            port,
            original_deadline,
        );
        let mut stream = TcpStream::connect(public).await.unwrap();
        stream.write_all(b"proof").await.unwrap();
        let mut echoed = [0; 5];
        timeout(Duration::from_millis(500), stream.read_exact(&mut echoed))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&echoed, b"proof");
        if renew {
            let next_deadline = original_deadline + Duration::from_secs(1);
            ingress.replace_live_deadline(next_deadline).unwrap();
            let mut byte = [0];
            // With no supervisor work after publication, the same connection
            // remains live past the original window, but not the new one.
            assert!(
                tokio::time::timeout_at(
                    original_deadline + Duration::from_millis(100),
                    stream.read(&mut byte)
                )
                .await
                .is_err()
            );
            assert_eq!(
                timeout(Duration::from_secs(2), stream.read(&mut byte))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            assert!(
                ingress
                    .replace_live_deadline(Instant::now() + Duration::from_secs(10))
                    .is_err()
            );
            assert!(TcpStream::connect(public).await.is_err());
            ingress.close().await.unwrap();
            assert!(child.wait().await.unwrap().success());
            return;
        }
        if explicit_close {
            ingress.close().await.unwrap();
            // A successful close is idempotent and cannot revive the window.
            ingress.close().await.unwrap();
            assert!(
                ingress
                    .replace_live_deadline(Instant::now() + Duration::from_secs(30))
                    .is_err()
            );
            assert!(TcpStream::connect(public).await.is_err());
        }
        let mut one = [0];
        assert_eq!(
            timeout(Duration::from_secs(2), stream.read(&mut one))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(TcpStream::connect(public).await.is_err());
        ingress.close().await.unwrap();
        assert!(child.wait().await.unwrap().success());
    }
}
