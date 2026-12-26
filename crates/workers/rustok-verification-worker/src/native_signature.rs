//! Native-specific signature-only adapter. The owner selects the exact
//! deployment policy, not a key or policy from the submitted bundle.
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use async_trait::async_trait;
use rustok_modules::{
    NativeServerPublicationAuthority, NativeServerPublicationCommand, NativeServerPublicationError,
    NativeServerSignatureBundleReader, NativeServerSignatureDecision,
    NativeServerSignatureVerifier, native_server_signature_payload,
    validate_native_server_signature_bundle,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::{Instant, timeout_at};

use crate::{
    CosignExecutionEnvironment,
    cosign::{
        VerificationAttemptError, VerificationWindow, new_trust_home, run_owned_verifier,
        validate_program,
    },
};

const MAX_POLICY_FILE_SIZE: u64 = 1024 * 1024;
const MAX_OUTPUT_SIZE: usize = 64 * 1024;

/// A mounted, digest-pinned public key exported from the deployment's signer
/// (including a KMS key). The verification worker needs no private key or
/// KMS signing credential. Trusted root is independently pinned as well.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerSignaturePolicy {
    pub policy_revision: String,
    pub registry: String,
    pub repository: String,
    pub signer_identity: String,
    pub public_key_path: PathBuf,
    pub public_key_digest: String,
    pub trusted_root_path: PathBuf,
    pub trusted_root_digest: String,
    /// Private-key deployments that explicitly prohibit public logging may
    /// select false. This is never a fallback after failed verification.
    pub require_transparency_log: bool,
    pub require_signed_timestamp: bool,
}

pub struct CosignNativeServerSignatureVerifier<R> {
    policy: NativeServerSignaturePolicy,
    reader: R,
    program: PathBuf,
    program_digest: String,
    timeout: Duration,
    environment: CosignExecutionEnvironment,
}

fn canonical(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn read_policy_file(path: &Path, digest: &str) -> Result<Vec<u8>, NativeServerPublicationError> {
    let unavailable = || NativeServerPublicationError::VerificationUnavailable;
    if !path.is_absolute() {
        return Err(unavailable());
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| unavailable())?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() == 0
        || metadata.len() > MAX_POLICY_FILE_SIZE
    {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| unavailable())?
        .take(MAX_POLICY_FILE_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_POLICY_FILE_SIZE || sha256(&bytes) != digest {
        return Err(unavailable());
    }
    Ok(bytes)
}

fn stage(root: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, NativeServerPublicationError> {
    let path = root.join(name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let unavailable = || NativeServerPublicationError::VerificationUnavailable;
    let mut file = options.open(&path).map_err(|_| unavailable())?;
    file.write_all(bytes).map_err(|_| unavailable())?;
    file.sync_all().map_err(|_| unavailable())?;
    Ok(path)
}

impl<R: NativeServerSignatureBundleReader> CosignNativeServerSignatureVerifier<R> {
    pub fn new(
        policy: NativeServerSignaturePolicy,
        reader: R,
        program: PathBuf,
        program_digest: String,
        timeout: Duration,
        environment: CosignExecutionEnvironment,
    ) -> Result<Self, NativeServerPublicationError> {
        let unavailable = || NativeServerPublicationError::VerificationUnavailable;
        if !canonical(&policy.policy_revision, 128)
            || !canonical(&policy.signer_identity, 256)
            || timeout.is_zero()
            || !cfg!(target_os = "linux")
            || Instant::now().checked_add(timeout).is_none()
            || (rustok_modules::OciArtifactReference {
                registry: policy.registry.clone(),
                repository: policy.repository.clone(),
                digest: format!("sha256:{}", "0".repeat(64)),
            })
            .validate()
            .is_err()
        {
            return Err(unavailable());
        }
        read_policy_file(&policy.public_key_path, &policy.public_key_digest)?;
        read_policy_file(&policy.trusted_root_path, &policy.trusted_root_digest)?;
        validate_program(&program, &program_digest).map_err(|_| unavailable())?;
        Ok(Self {
            policy,
            reader,
            program,
            program_digest,
            timeout,
            environment,
        })
    }

    fn authorize(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<(), NativeServerPublicationError> {
        let p = &self.policy;
        if p.policy_revision != authority.policy_revision
            || p.policy_revision != command.policy_revision
            || p.signer_identity != authority.signer_identity
            || p.registry != authority.registry
            || p.repository != authority.repository
            || p.registry != command.artifact.registry
            || p.repository != command.artifact.repository
            || p.registry != command.signature.registry
            || p.repository != command.signature.repository
            || command.artifact.digest == command.signature.digest
            || command.artifact.validate().is_err()
            || command.signature.validate().is_err()
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(())
    }
}

#[async_trait]
impl<R: NativeServerSignatureBundleReader> NativeServerSignatureVerifier
    for CosignNativeServerSignatureVerifier<R>
{
    async fn verify_signature(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerSignatureDecision, NativeServerPublicationError> {
        let unavailable = || NativeServerPublicationError::VerificationUnavailable;
        self.authorize(command, authority)?;
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(unavailable)?;
        let window = VerificationWindow::new(deadline, None).map_err(|_| unavailable())?;
        let bundle = timeout_at(
            deadline,
            self.reader
                .read_bundle(&command.artifact, &command.signature),
        )
        .await
        .map_err(|_| unavailable())??;
        validate_native_server_signature_bundle(&command.artifact, &bundle)?;
        let payload = native_server_signature_payload(&command.artifact)?;
        // Snapshot trusted keyed material into the private directory, hash
        // before use and never allow bundle-provided certificate/key selection.
        let policy = self.policy.clone();
        let (home, key, root, subject, bundle) = timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                let key = read_policy_file(&policy.public_key_path, &policy.public_key_digest)?;
                let root =
                    read_policy_file(&policy.trusted_root_path, &policy.trusted_root_digest)?;
                let home = new_trust_home()
                    .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
                let key = stage(home.path(), "signer.pub", &key)?;
                let root = stage(home.path(), "trusted-root.json", &root)?;
                let subject = stage(home.path(), "subject", &payload)?;
                let bundle = stage(home.path(), "signature.json", &bundle)?;
                Ok::<_, NativeServerPublicationError>((home, key, root, subject, bundle))
            }),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())??;
        validate_program(&self.program, &self.program_digest).map_err(|_| unavailable())?;
        let mut process = Command::new(&self.program);
        self.environment.configure(&mut process, home.path());
        process
            .arg("verify-blob")
            .arg("--key")
            .arg(&key)
            .arg("--trusted-root")
            .arg(&root)
            .arg("--bundle")
            .arg(&bundle)
            .arg(if self.policy.require_transparency_log {
                "--rekor-threshold=1"
            } else {
                "--rekor-threshold=0"
            })
            .arg(if self.policy.require_signed_timestamp {
                "--timestamp-threshold=1"
            } else {
                "--timestamp-threshold=0"
            })
            .arg("--")
            .arg(&subject)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        run_owned_verifier(&mut process, window, MAX_OUTPUT_SIZE)
            .await
            .map_err(|error| match error {
                VerificationAttemptError::Rejected(_) => {
                    NativeServerPublicationError::VerificationRejected
                }
                VerificationAttemptError::Unavailable(_) => unavailable(),
            })?;
        window.ensure_live().map_err(|_| unavailable())?;
        // A policy file change during the command must not authorize a receipt.
        let policy = self.policy.clone();
        timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                read_policy_file(&policy.public_key_path, &policy.public_key_digest)?;
                read_policy_file(&policy.trusted_root_path, &policy.trusted_root_digest)?;
                Ok::<_, NativeServerPublicationError>(())
            }),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())??;
        self.authorize(command, authority)?;
        window.ensure_live().map_err(|_| unavailable())?;
        Ok(NativeServerSignatureDecision {
            artifact: command.artifact.clone(),
            signature: command.signature.clone(),
            policy_revision: self.policy.policy_revision.clone(),
            signer_identity: self.policy.signer_identity.clone(),
            verified: true,
        })
    }
}

#[cfg(test)]
mod tests;
