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

const CHILD_PORT: &str = "RUSTOK_MANAGED_TEST_PORT";
const CHILD_RELEASE: &str = "RUSTOK_MANAGED_TEST_RELEASE";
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

fn snapshot(root: &Path) -> NativeRoleProbeSnapshot {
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
            }
            Err(error) => {
                assert!(!clean, "{error}");
                assert!(error.contains("without confirming clean drain"));
            }
        }
    }
}
