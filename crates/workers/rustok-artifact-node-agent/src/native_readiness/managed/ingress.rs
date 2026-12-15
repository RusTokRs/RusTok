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

/// Owns the real local ingress. Dropping the guard withdraws the listener
/// and all in-flight connections instead of leaving a detached forwarder.
pub(super) struct LocalIngress {
    task: JoinHandle<()>,
    deadline: watch::Sender<Option<Instant>>,
}

impl LocalIngress {
    pub(super) fn start(
        listener: TcpListener,
        process: ListeningSocket,
        executable: PathBuf,
        port: u16,
        deadline: Option<Instant>,
    ) -> Self {
        let (deadline, mut window) = watch::channel(deadline);
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                let until = *window.borrow_and_update();
                if until.is_some_and(|until| Instant::now() >= until) {
                    break;
                }
                tokio::select! {
                    biased;
                    changed = window.changed() => {
                        if changed.is_err() { break; }
                    }
                    _ = async { if let Some(until) = until { sleep_until(until).await } else { std::future::pending::<()>().await } } => {}
                    _ = connections.join_next(), if !connections.is_empty() => {}
                    accepted = listener.accept(), if connections.len() < INGRESS_LIMIT => {
                        let Ok((mut client, _)) = accepted else { break; };
                        if window.borrow().is_some_and(|until| Instant::now() >= until) {
                            break;
                        }
                        let executable = executable.clone();
                        connections.spawn(async move {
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
                            if verify().await {
                                if let Err(error) = copy_bidirectional(&mut client, &mut upstream).await {
                                    tracing::debug!(kind = ?error.kind(), "local Core connection ended");
                                }
                            }
                        });
                    }
                }
            }
        });
        Self { task, deadline }
    }

    /// Change a still-live bounded window without replacing the listener or
    /// the connections it owns. Unbounded first-install ingress is unchanged.
    /// The supervisor must prove the owner transition before calling this.
    pub(super) fn replace_live_deadline(&mut self, next: Instant) -> Result<(), String> {
        if !self.task.is_finished()
            && self.deadline.send_if_modified(|current| {
                let now = Instant::now();
                if !current.is_some_and(|until| now < until) || now >= next {
                    return false;
                }
                *current = Some(next);
                true
            })
        {
            Ok(())
        } else {
            Err("successor ingress window is no longer live".into())
        }
    }

    pub(super) fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub(super) fn withdraw(&self) {
        self.task.abort();
    }

    pub(super) async fn close(&mut self) {
        self.withdraw();
        if let Err(error) = (&mut self.task).await
            && !error.is_cancelled()
        {
            tracing::warn!("local Core ingress task did not exit normally");
        }
    }
}

impl Drop for LocalIngress {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
#[tokio::test]
async fn expired_ingress_window_cannot_be_replaced_even_before_the_task_wakes() {
    let (deadline, _window) = watch::channel(Some(Instant::now() - Duration::from_millis(1)));
    let mut bridge = LocalIngress {
        task: tokio::spawn(std::future::pending()),
        deadline,
    };
    assert!(
        bridge
            .replace_live_deadline(Instant::now() + Duration::from_secs(1))
            .is_err()
    );
    bridge.close().await;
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
        let mut ingress = LocalIngress::start(
            entry,
            ListeningSocket { pid, identity },
            executable,
            port,
            Some(Instant::now() + Duration::from_millis(650)),
        );
        let mut stream = TcpStream::connect(public).await.unwrap();
        stream.write_all(b"proof").await.unwrap();
        let mut echoed = [0; 5];
        timeout(Duration::from_millis(500), stream.read_exact(&mut echoed))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&echoed, b"proof");
        let mut one = [0];
        assert_eq!(
            timeout(Duration::from_secs(2), stream.read(&mut one))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(TcpStream::connect(public).await.is_err());
        ingress.close().await;
        assert!(child.wait().await.unwrap().success());
    }
}
