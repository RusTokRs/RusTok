use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use rustok_runtime::{
    InstanceLayout, InstancePlacement, RoleMaterializationRequest, materialize_role,
    prepare_instance_layout, snapshot_native_role_for_probe,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{StartupProbeError, run};

struct TestRoot(PathBuf);

impl Drop for TestRoot {
    fn drop(&mut self) {
        if self.0.exists()
            && let Err(error) = fs::remove_dir_all(&self.0)
        {
            tracing::warn!(%error, "failed to remove startup probe test fixture");
        }
    }
}

fn stage_exit_zero() -> (TestRoot, InstanceLayout, RoleMaterializationRequest) {
    // Some Linux distributions implement /bin/true as a multicall binary
    // whose behavior changes when copied to the probe's executable name.
    let fixture =
        TestRoot(std::env::temp_dir().join(format!("rustok-probe-fixture-{}", Uuid::new_v4())));
    fs::create_dir(&fixture.0).unwrap();
    let source = fixture.0.join("exit-zero.sh");
    fs::write(&source, b"#!/bin/sh\nexit 0\n").unwrap();
    stage(&source)
}

fn stage(source: &Path) -> (TestRoot, InstanceLayout, RoleMaterializationRequest) {
    let root = TestRoot(std::env::temp_dir().join(format!("rustok-probe-test-{}", Uuid::new_v4())));
    let layout = InstanceLayout::resolve(
        InstancePlacement::new(root.0.display().to_string()),
        std::env::temp_dir(),
    )
    .unwrap();
    prepare_instance_layout(&layout).unwrap();
    let mut input = fs::File::open(source).unwrap();
    let mut buffer = [0_u8; 64 * 1024];
    let mut digest = Sha256::new();
    loop {
        let count = input.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let request = RoleMaterializationRequest {
        operation_id: Uuid::new_v4(),
        role: "monolith".into(),
        bundle_digest: format!("sha256:{}", "b".repeat(64)),
        artifact_digest: format!("sha256:{}", hex::encode(digest.finalize())),
    };
    let staged = layout
        .deployment_cache_entry(&request.artifact_digest)
        .unwrap();
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::copy(source, staged).unwrap();
    materialize_role(&layout, request.clone()).unwrap();
    (root, layout, request)
}

#[test]
fn rejects_a_changed_role_before_launch() {
    let (_root, layout, request) = stage_exit_zero();
    let installed = layout
        .platform_role(&request.bundle_digest, &request.role)
        .unwrap()
        .join("artifact");
    fs::write(installed, b"wrong bytes").unwrap();
    assert!(matches!(
        snapshot_native_role_for_probe(&layout, &request),
        Err(rustok_runtime::RoleMaterializationError::DigestMismatch { .. })
    ));
}

#[test]
fn probe_snapshot_requires_the_exact_operation_journal() {
    let (_root, layout, request) = stage_exit_zero();
    let mut unrelated = request.clone();
    unrelated.operation_id = Uuid::new_v4();
    assert!(snapshot_native_role_for_probe(&layout, &unrelated).is_err());
    assert!(snapshot_native_role_for_probe(&layout, &request).is_ok());
}

#[tokio::test]
async fn a_successful_exit_without_the_challenge_reply_is_not_evidence() {
    let (_root, layout, request) = stage_exit_zero();
    let snapshot = snapshot_native_role_for_probe(&layout, &request).unwrap();
    let directory = snapshot.working_directory().to_owned();
    let result = run(snapshot, None).await.unwrap();
    assert!(
        matches!(result, Err(StartupProbeError::Reply)),
        "{result:?}"
    );
    assert!(!directory.exists());
}

#[tokio::test]
#[ignore = "requires a built Core rustok-server at RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY"]
async fn exact_server_child_answers_offline_even_if_original_path_changes() {
    let server =
        PathBuf::from(std::env::var_os("RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY").unwrap());
    let (_root, layout, request) = stage(&server);
    let snapshot = snapshot_native_role_for_probe(&layout, &request).unwrap();
    let directory = snapshot.working_directory().to_owned();
    let installed = layout
        .platform_role(&request.bundle_digest, &request.role)
        .unwrap()
        .join("artifact");
    fs::write(installed, b"replaced after taking the private copy").unwrap();
    let response = run(snapshot, None).await.unwrap().unwrap();
    assert!(response.matches_challenge(response.nonce));
    assert!(!directory.exists());
}
