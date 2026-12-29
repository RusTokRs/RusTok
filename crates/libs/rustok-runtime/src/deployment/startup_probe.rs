//! File and wire contract for a native process-only startup probe.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{RoleMaterializationError, RoleMaterializationRequest};
use crate::InstanceLayout;

#[cfg(windows)]
mod windows;

pub const NATIVE_STARTUP_PROBE_COMMAND: &str = "native-startup-probe";

/// One response from the exact child on its private stdout pipe. This is
/// process-start evidence only, never application availability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeStartupProbeResponse {
    pub nonce: Uuid,
    pub composition_revision: String,
    pub composition_hash: String,
}

impl NativeStartupProbeResponse {
    pub fn matches_challenge(&self, nonce: Uuid) -> bool {
        !nonce.is_nil()
            && self.nonce == nonce
            && self
                .composition_revision
                .starts_with("rustok-distribution@")
            && self.composition_revision.len() > "rustok-distribution@".len()
            && self.composition_revision.len() <= 128
            && self.composition_revision.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'@' | b'.' | b'-' | b'+' | b'_')
            })
            && self.composition_hash.len() == 64
            && self
                .composition_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }
}

/// Read/execute-only copy in a unique, operations-account-owned directory.
/// Keep the snapshot alive until the verifier exits. Candidate service
/// accounts must not have access to the caller's operations workspace.
#[derive(Debug)]
pub struct NativeRoleProbeSnapshot {
    #[cfg(any(target_os = "linux", windows))]
    executable: std::path::PathBuf,
    #[cfg(any(target_os = "linux", windows))]
    artifact_digest: String,
    #[cfg(any(target_os = "linux", windows))]
    operation_id: uuid::Uuid,
    #[cfg(any(target_os = "linux", windows))]
    role: String,
    #[cfg(target_os = "linux")]
    directory: tempfile::TempDir,
    // Close the file pin before removing the directory on Windows.
    #[cfg(windows)]
    _pin: std::fs::File,
    #[cfg(windows)]
    directory: windows::PrivateDirectory,
}

#[cfg(any(target_os = "linux", windows))]
impl NativeRoleProbeSnapshot {
    pub fn executable(&self) -> &std::path::Path {
        &self.executable
    }

    pub fn artifact_digest(&self) -> &str {
        &self.artifact_digest
    }

    pub fn operation_id(&self) -> uuid::Uuid {
        self.operation_id
    }

    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn working_directory(&self) -> &std::path::Path {
        self.directory.path()
    }
}

#[cfg(any(target_os = "linux", windows))]
pub fn snapshot_native_role_for_probe(
    layout: &InstanceLayout,
    request: &RoleMaterializationRequest,
) -> Result<NativeRoleProbeSnapshot, RoleMaterializationError> {
    use super::{
        ARTIFACT_FILE, RoleMaterializationReceipt, io_error, validate_request,
        verify_journal_receipt,
    };

    validate_request(request)?;
    let role_path = layout.platform_role(&request.bundle_digest, &request.role)?;
    let receipt_path = layout
        .deployment_operation_journal(&request.operation_id.to_string())?
        .join(format!("{}.json", request.role));
    crate::layout::reject_managed_links(layout.root(), &receipt_path)?;
    let metadata = std::fs::symlink_metadata(&receipt_path)
        .map_err(|source| io_error(&receipt_path, source))?;
    verify_journal_receipt(
        &receipt_path,
        &metadata,
        &RoleMaterializationReceipt {
            operation_id: request.operation_id,
            role: request.role.clone(),
            bundle_digest: request.bundle_digest.clone(),
            artifact_digest: request.artifact_digest.clone(),
            materialization_path: role_path.display().to_string(),
            resumed: false,
        },
    )?;
    let artifact = role_path.join(ARTIFACT_FILE);
    crate::layout::reject_managed_links(layout.root(), &artifact)?;
    let work = layout.work();
    crate::layout::reject_managed_links(layout.root(), &work)?;
    snapshot_verified_file(&artifact, &work, request)
}

/// Before a fresh installer creates its target layout, a separately trusted
/// supervisor can select an exact staged executable by digest. Use the same
/// private executable snapshot and owned process verifier as materialized
/// roles, without manufacturing a role journal or touching the target root.
/// The caller must independently authenticate the request and keep its
/// authority current. This does not authorize launch or serving.
#[cfg(any(target_os = "linux", windows))]
pub fn snapshot_staged_native_role_for_probe(
    artifact: &std::path::Path,
    request: &RoleMaterializationRequest,
) -> Result<NativeRoleProbeSnapshot, RoleMaterializationError> {
    super::validate_request(request)?;
    if !artifact.is_absolute() {
        return Err(RoleMaterializationError::InvalidRequest);
    }
    let temporary = std::env::temp_dir();
    let work =
        std::fs::canonicalize(&temporary).map_err(|source| super::io_error(&temporary, source))?;
    snapshot_verified_file(artifact, &work, request)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn snapshot_staged_native_role_for_probe(
    _artifact: &std::path::Path,
    _request: &RoleMaterializationRequest,
) -> Result<NativeRoleProbeSnapshot, RoleMaterializationError> {
    Err(RoleMaterializationError::ProbeSnapshotUnsupported)
}

#[cfg(any(target_os = "linux", windows))]
fn snapshot_verified_file(
    artifact: &std::path::Path,
    work: &std::path::Path,
    request: &RoleMaterializationRequest,
) -> Result<NativeRoleProbeSnapshot, RoleMaterializationError> {
    use super::{copy_and_verify, io_error, verify_native_artifact_digest};
    #[cfg(target_os = "linux")]
    use std::{
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
    };

    verify_native_artifact_digest(artifact, &request.artifact_digest)?;
    #[cfg(target_os = "linux")]
    let directory = tempfile::Builder::new()
        .prefix("native-probe-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(work)
        .map_err(|error| io_error(work, error))?;
    #[cfg(windows)]
    let directory =
        windows::PrivateDirectory::create(work).map_err(|error| io_error(work, error))?;
    let executable = directory
        .path()
        .join(format!("rustok-server{}", std::env::consts::EXE_SUFFIX));

    copy_and_verify(artifact, &executable, &request.artifact_digest)?;
    #[cfg(target_os = "linux")]
    fs::set_permissions(&executable, Permissions::from_mode(0o500))
        .map_err(|error| io_error(&executable, error))?;
    #[cfg(windows)]
    let pin = {
        let handle =
            windows::pin_executable(&executable).map_err(|error| io_error(&executable, error))?;
        // The file cannot be opened for mutation while the pin is held.
        verify_native_artifact_digest(&executable, &request.artifact_digest)?;
        handle
    };
    Ok(NativeRoleProbeSnapshot {
        executable,
        artifact_digest: request.artifact_digest.clone(),
        operation_id: request.operation_id,
        role: request.role.clone(),
        #[cfg(windows)]
        _pin: pin,
        directory,
    })
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn snapshot_native_role_for_probe(
    _layout: &InstanceLayout,
    _request: &RoleMaterializationRequest,
) -> Result<NativeRoleProbeSnapshot, RoleMaterializationError> {
    Err(RoleMaterializationError::ProbeSnapshotUnsupported)
}

/// The shared process-only verifier, used by a live assignment observer or
/// a separately authorized deployment operator. The caller must supervise
/// its authority while observing and explicitly settle the child before
/// accepting the response. This does not constitute process readiness.
#[cfg(any(target_os = "linux", windows))]
pub struct NativeStartupProbe {
    child: crate::native_process::OwnedNativeChild,
    _snapshot: NativeRoleProbeSnapshot,
    nonce: Uuid,
}

#[derive(Debug, thiserror::Error)]
pub enum NativeStartupProbeError {
    #[error("native startup probing is unsupported on this host")]
    Unsupported,
    #[error("could not start the verified native verifier")]
    Spawn,
    #[error("native startup verifier setup failed; forced exit confirmed")]
    SetupStopped,
    #[error("native startup verifier did not exit successfully")]
    Exit,
    #[error("native startup verifier did not return its exact bounded challenge response")]
    Reply,
    #[error("native startup verifier exceeded its deadline")]
    Timeout,
    #[error("native startup verifier termination was not confirmed")]
    Cleanup,
}

#[cfg(any(target_os = "linux", windows))]
impl NativeStartupProbe {
    pub async fn start(snapshot: NativeRoleProbeSnapshot) -> Result<Self, NativeStartupProbeError> {
        use crate::native_process::{NativeSpawnError, OwnedNativeChild};
        use NativeStartupProbeError as Error;
        use std::process::Stdio;
        let nonce = Uuid::new_v4();
        let mut command = crate::native_process::command(&snapshot).map_err(|_| Error::Spawn)?;
        command
            .arg(NATIVE_STARTUP_PROBE_COMMAND)
            .arg(nonce.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = OwnedNativeChild::spawn(&mut command)
            .await
            .map_err(|error| match error {
                NativeSpawnError::Start(_) => Error::Spawn,
                NativeSpawnError::SetupStopped(_) => Error::SetupStopped,
                NativeSpawnError::SetupUnconfirmed(_) => Error::Cleanup,
            })?;
        Ok(Self {
            child,
            _snapshot: snapshot,
            nonce,
        })
    }

    /// The caller may cancel this future at an authority boundary. The child
    /// remains owned by the probe and must then be settled before returning.
    pub async fn observe(&mut self) -> Result<NativeStartupProbeResponse, NativeStartupProbeError> {
        use NativeStartupProbeError as Error;
        use tokio::{io::AsyncReadExt, time::timeout};
        const MAX_REPLY_BYTES: usize = 4096;
        let stdout = self.child.take_stdout().ok_or(Error::Reply)?;
        timeout(std::time::Duration::from_secs(15), async {
            let mut output = Vec::new();
            stdout
                .take((MAX_REPLY_BYTES + 1) as u64)
                .read_to_end(&mut output)
                .await
                .map_err(|_| Error::Reply)?;
            if output.len() > MAX_REPLY_BYTES {
                return Err(Error::Reply);
            }
            if !self.child.wait().await.map_err(|_| Error::Exit)?.success() {
                return Err(Error::Exit);
            }
            let response: NativeStartupProbeResponse =
                serde_json::from_slice(&output).map_err(|_| Error::Reply)?;
            if !response.matches_challenge(self.nonce) {
                return Err(Error::Reply);
            }
            Ok(response)
        })
        .await
        .unwrap_or(Err(Error::Timeout))
    }

    /// Confirm settlement (including forced exit after a cancelled
    /// observation) before releasing the private executable snapshot.
    pub async fn settle(mut self) -> Result<(), NativeStartupProbeError> {
        self.child
            .terminate()
            .await
            .map(|_| ())
            .map_err(|_| NativeStartupProbeError::Cleanup)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod process_tests {
    use super::*;
    use crate::{InstancePlacement, materialize_role, prepare_instance_layout};
    use sha2::{Digest, Sha256};
    use std::{fs, time::Duration};

    fn snapshot(script: &[u8]) -> (tempfile::TempDir, NativeRoleProbeSnapshot) {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstanceLayout::resolve(
            InstancePlacement::new(dir.path().join("instance").display().to_string()),
            dir.path(),
        )
        .unwrap();
        prepare_instance_layout(&layout).unwrap();
        let request = RoleMaterializationRequest {
            operation_id: Uuid::new_v4(),
            role: "api".into(),
            bundle_digest: format!("sha256:{}", "a".repeat(64)),
            artifact_digest: format!("sha256:{}", hex::encode(Sha256::digest(script))),
        };
        let cache = layout
            .deployment_cache_entry(&request.artifact_digest)
            .unwrap();
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(cache, script).unwrap();
        materialize_role(&layout, request.clone()).unwrap();
        let snapshot = snapshot_native_role_for_probe(&layout, &request).unwrap();
        (dir, snapshot)
    }

    #[tokio::test]
    async fn staged_probe_uses_private_exact_image_without_instance_layout() {
        let dir = tempfile::tempdir().unwrap();
        let artifact = dir.path().join("staged-executable");
        let script = br#"#!/bin/sh
printf '{"nonce":"%s","composition_revision":"rustok-distribution@fixture","composition_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}' "$2"
"#;
        fs::write(&artifact, script).unwrap();
        let request = RoleMaterializationRequest {
            operation_id: Uuid::new_v4(),
            role: "monolith".into(),
            bundle_digest: format!("sha256:{}", "a".repeat(64)),
            artifact_digest: format!("sha256:{}", hex::encode(Sha256::digest(script))),
        };
        let image = snapshot_staged_native_role_for_probe(&artifact, &request).unwrap();
        let work = image.working_directory().to_owned();
        assert_ne!(work, dir.path());
        assert_eq!(image.artifact_digest(), request.artifact_digest);
        // Replacing the source after snapshotting cannot select a new child.
        fs::write(&artifact, b"tampered").unwrap();
        let mut probe = NativeStartupProbe::start(image).await.unwrap();
        assert_eq!(
            probe.observe().await.unwrap().composition_revision,
            "rustok-distribution@fixture"
        );
        probe.settle().await.unwrap();
        assert!(!work.exists());
        assert!(snapshot_staged_native_role_for_probe(&artifact, &request).is_err());
        fs::write(&artifact, script).unwrap();
        let link = dir.path().join("linked");
        std::os::unix::fs::symlink(&artifact, &link).unwrap();
        assert!(snapshot_staged_native_role_for_probe(&link, &request).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn shared_probe_checks_nonce_and_settles_cancellation() {
        let (_root, image) = snapshot(br#"#!/bin/sh
printf '{"nonce":"%s","composition_revision":"rustok-distribution@fixture","composition_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}' "$2"
"#);
        let work = image.working_directory().to_owned();
        let mut probe = NativeStartupProbe::start(image).await.unwrap();
        let reply = probe.observe().await.unwrap();
        assert!(reply.matches_challenge(reply.nonce));
        probe.settle().await.unwrap();
        assert!(!work.exists());

        let (_root, image) = snapshot(br#"#!/bin/sh
printf '{"nonce":"00000000-0000-0000-0000-000000000001","composition_revision":"rustok-distribution@fixture","composition_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}'
"#);
        let mut probe = NativeStartupProbe::start(image).await.unwrap();
        assert!(matches!(
            probe.observe().await,
            Err(NativeStartupProbeError::Reply)
        ));
        probe.settle().await.unwrap();

        let (_root, image) = snapshot(b"#!/bin/sh\nprintf started > started\nexec /bin/sleep 60\n");
        let work = image.working_directory().to_owned();
        let mut probe = NativeStartupProbe::start(image).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !work.join("started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // Cancel only the observation future; the exact owned child stays
        // live until confirmed forced settlement, not until natural exit.
        assert!(
            tokio::time::timeout(Duration::from_millis(20), probe.observe())
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(5), probe.settle())
            .await
            .unwrap()
            .unwrap();
        assert!(!work.exists());
    }
}
