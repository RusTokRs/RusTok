use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rustok_runtime::{
    InstanceLayout, InstancePlacement, RoleMaterializationRequest, materialize_role,
    prepare_instance_layout, snapshot_native_role_for_probe,
};
use sha2::{Digest, Sha256};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use super::*;

pub(super) const CHILD_PORT: &str = "RUSTOK_MANAGED_TEST_PORT";
const CHILD_RELEASE: &str = "RUSTOK_MANAGED_TEST_RELEASE";
pub(super) const CHILD_HTTP: &str = "RUSTOK_MANAGED_TEST_HTTP";
const CHILD_ERROR: &str = "RUSTOK_MANAGED_TEST_ERROR";

struct TestRoot(PathBuf);

impl Drop for TestRoot {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(%error, "failed to remove managed drain test fixture");
        }
    }
}

#[test]
fn managed_child_fixture() {
    let Ok(port) = std::env::var(CHILD_PORT) else {
        return;
    };
    let listener = std::net::TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    if std::env::var_os(CHILD_HTTP).is_some() {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let admitted = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn({
            let admitted = Arc::clone(&admitted);
            let stopped = Arc::clone(&stopped);
            move || {
                while !stopped.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream
                                .set_read_timeout(Some(Duration::from_secs(1)))
                                .unwrap();
                            let mut request = String::new();
                            if !matches!(BufReader::new(&mut stream).read_line(&mut request), Ok(n) if n > 0)
                            {
                                continue;
                            }
                            let ready = request.starts_with("GET /health/ready ");
                            let (code, body) = if ready {
                                ("200 OK", r#"{"status":"ok"}"#)
                            } else if admitted.load(Ordering::Acquire) {
                                ("200 OK", "{}")
                            } else {
                                ("503 Service Unavailable", "{}")
                            };
                            if let Err(err) = write!(
                                stream,
                                "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            ) {
                                tracing::debug!(%err, "test client disconnected");
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("test listener: {error}"),
                    }
                }
            }
        });
        let mut pipe = std::io::stdin();
        let mut admit = [0];
        pipe.read_exact(&mut admit).unwrap();
        assert_eq!(admit, [rustok_runtime::MANAGED_CORE_ADMIT_TRAFFIC]);
        admitted.store(true, Ordering::Release);
        assert_eq!(pipe.read(&mut admit).unwrap(), 0);
        stopped.store(true, Ordering::Release);
        server.join().unwrap();
        return;
    }
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
    let release = std::env::var_os(CHILD_RELEASE).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !Path::new(&release).exists() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(std::env::var_os(CHILD_ERROR).is_none());
    drop(listener);
}

pub(super) fn snapshot(root: &Path) -> NativeRoleProbeSnapshot {
    let layout = InstanceLayout::resolve(
        InstancePlacement::new(root.join("instance").display().to_string()),
        root,
    )
    .unwrap();
    prepare_instance_layout(&layout).unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut hash = Sha256::new();
    let mut file = std::fs::File::open(&exe).unwrap();
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).unwrap();
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let request = RoleMaterializationRequest {
        operation_id: Uuid::new_v4(),
        role: "monolith".into(),
        bundle_digest: format!("sha256:{}", "1".repeat(64)),
        artifact_digest: format!("sha256:{}", hex::encode(hash.finalize())),
    };
    let cache = layout
        .deployment_cache_entry(&request.artifact_digest)
        .unwrap();
    std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
    std::fs::copy(exe, cache).unwrap();
    materialize_role(&layout, request.clone()).unwrap();
    snapshot_native_role_for_probe(&layout, &request).unwrap()
}

#[tokio::test]
async fn managed_drain_waits_for_exact_child_and_refuses_unclean_exit() {
    let root =
        TestRoot(std::env::temp_dir().join(format!("rustok-managed-test-{}", Uuid::new_v4())));
    std::fs::create_dir(&root.0).unwrap();
    let snapshot = snapshot(&root.0);
    for clean in [true, false] {
        let port_holder = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = port_holder.local_addr().unwrap().port();
        drop(port_holder);
        let release = root.0.join(format!("release-{clean}"));
        let mut command = crate::native_process::command(&snapshot).unwrap();
        command
            .args([
                "--exact",
                "native_readiness::managed::tests::managed_child_fixture",
            ])
            .env(CHILD_PORT, port.to_string())
            .env(CHILD_RELEASE, &release)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !clean {
            command.env(CHILD_ERROR, "1");
        }
        let mut child = command.spawn().unwrap();
        let expected_pid = child.id().unwrap();
        let foreign = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(
            ManagedNativeDrain::track(&snapshot, &mut child, foreign.local_addr().unwrap().port())
                .await
                .is_err()
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while exact_listener(&mut child, &snapshot, port).await.is_err() {
            assert!(child.try_wait().unwrap().is_none() && Instant::now() < deadline);
            sleep(Duration::from_millis(20)).await;
        }
        let mut drain = ManagedNativeDrain::track(&snapshot, &mut child, port)
            .await
            .unwrap();
        assert!(drain.drain(Duration::ZERO).await.is_err());
        let expired = drain
            .drain_with_authority(Duration::from_secs(3), || false)
            .await
            .unwrap_err();
        assert!(expired.contains("dispatch expired before EOF"));
        assert!(!drain.requested);
        assert!(drain.child.stdin.is_some());
        if clean {
            // Even once EOF is sent, the live child must not produce a receipt.
            assert!(drain.drain(Duration::from_secs(3)).await.is_err());
            assert!(drain.requested);
        }
        std::fs::write(release, []).unwrap();
        match drain.drain(Duration::from_secs(5)).await {
            Ok(evidence) => {
                assert!(clean);
                assert_eq!(evidence.pid(), expected_pid);
                assert_eq!(evidence.artifact_digest(), snapshot.artifact_digest());
                let node = Uuid::new_v4();
                let mut work = crate::native_preparer::test_work(node, b"new-core");
                let digest = Some(evidence.artifact_digest().to_owned());
                work.assignment.predecessor_artifact_digest = digest.clone();
                assert!(!evidence.matches_assignment_predecessor(&work, node));
                work.rollout.predecessor_rollout_id = Some(Uuid::new_v4());
                assert!(!evidence.matches_assignment_predecessor(&work, node));
                work.rollout.predecessor_rollout_id = Some(snapshot.operation_id());
                assert!(evidence.matches_assignment_predecessor(&work, node));
                assert!(!evidence.matches_assignment_predecessor(&work, Uuid::new_v4()));
                work.assignment.predecessor_artifact_digest = None;
                assert!(!evidence.matches_assignment_predecessor(&work, node));

                // A new desired rollout may have revoked the old lease
                // before the owner acknowledges the stop. Keep the exact
                // OS exit evidence even while the service reports failure.
                let termination = super::ManagedFirstInstallTermination {
                    exit: evidence,
                    supervision_error: Some("execution lease revoked".into()),
                    owner_report_error: Some("stale owner assignment".into()),
                    local_fence_error: None,
                    planned_drain: None,
                };
                work.assignment.predecessor_artifact_digest = digest;
                assert!(termination.exit.matches_assignment_predecessor(&work, node));
                assert_eq!(
                    termination.into_service_result().unwrap_err(),
                    "execution lease revoked"
                );
            }
            Err(error) => {
                assert!(!clean, "{error}");
                assert!(error.contains("without confirming clean drain"));
            }
        }
    }
}
