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
        ARTIFACT_FILE, copy_and_verify, io_error, validate_request, verify_regular_digest,
    };
    #[cfg(target_os = "linux")]
    use std::{
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
    };

    validate_request(request)?;
    let artifact = layout
        .platform_role(&request.bundle_digest, &request.role)?
        .join(ARTIFACT_FILE);
    crate::layout::reject_managed_links(layout.root(), &artifact)?;
    verify_regular_digest(&artifact, &request.artifact_digest)?;

    let work = layout.work();
    crate::layout::reject_managed_links(layout.root(), &work)?;
    #[cfg(target_os = "linux")]
    let directory = tempfile::Builder::new()
        .prefix("native-probe-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(&work)
        .map_err(|error| io_error(&work, error))?;
    #[cfg(windows)]
    let directory =
        windows::PrivateDirectory::create(&work).map_err(|error| io_error(&work, error))?;
    let executable = directory
        .path()
        .join(format!("rustok-server{}", std::env::consts::EXE_SUFFIX));

    copy_and_verify(&artifact, &executable, &request.artifact_digest)?;
    #[cfg(target_os = "linux")]
    fs::set_permissions(&executable, Permissions::from_mode(0o500))
        .map_err(|error| io_error(&executable, error))?;
    #[cfg(windows)]
    let pin = {
        let handle =
            windows::pin_executable(&executable).map_err(|error| io_error(&executable, error))?;
        // The file cannot be opened for mutation while the pin is held.
        verify_regular_digest(&executable, &request.artifact_digest)?;
        handle
    };
    Ok(NativeRoleProbeSnapshot {
        executable,
        artifact_digest: request.artifact_digest.clone(),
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
