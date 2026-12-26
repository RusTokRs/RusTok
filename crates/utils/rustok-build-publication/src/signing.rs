use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use rustok_modules::{COSIGN_OCI_TAGGED_EVIDENCE_FLAG, OciArtifactReference};
use thiserror::Error;
use tokio::{
    io::AsyncReadExt,
    sync::Mutex,
    time::{Instant, timeout_at},
};

use crate::credentials::{
    CosignWorkDirectory, RegistryCredentialError, RegistryCredentialLease, validate_fixed_program,
    validate_publication_process_host,
};

/// Fixed predicate classes emitted by the publication boundary. Arbitrary
/// predicate labels are intentionally not accepted from callers because the
/// verification worker requires exactly these two signed attestations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CosignAttestationPredicate {
    SlsaProvenance,
    CycloneDx,
}

impl CosignAttestationPredicate {
    pub fn cosign_type(self) -> &'static str {
        match self {
            Self::SlsaProvenance => "https://slsa.dev/provenance/v1",
            Self::CycloneDx => "https://cyclonedx.org/bom",
        }
    }
}

const COSIGN_HOME_ENV: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

pub struct CosignArtifactSigner {
    program: PathBuf,
    program_digest: String,
    key_reference: String,
    // Take the cache out of its slot before a launch. Cancellation, timeout
    // or failed settlement drops that generation; the next invocation can
    // never use a directory that an abandoned updater may still access.
    trust_home: Mutex<Option<CosignWorkDirectory>>,
}

impl std::fmt::Debug for CosignArtifactSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CosignArtifactSigner")
            .field("program", &self.program)
            .field("program_digest", &self.program_digest)
            .field("key_reference", &self.key_reference)
            .finish()
    }
}

#[derive(Debug, Error)]
pub enum CosignSigningError {
    #[error("artifact signing was rejected")]
    Rejected,
    #[error("artifact signing timed out")]
    TimedOut,
    #[error("artifact signer is unavailable: {0}")]
    Unavailable(String),
    #[error(transparent)]
    Credential(#[from] RegistryCredentialError),
}

impl CosignArtifactSigner {
    pub fn new(
        program: PathBuf,
        program_digest: String,
        key_reference: String,
    ) -> Result<Self, String> {
        validate_publication_process_host()?;
        validate_fixed_program(&program, &program_digest, "Cosign program")?;
        if !is_kms_key_reference(&key_reference) {
            return Err("Cosign key reference must use an approved KMS provider URI".to_string());
        }
        let trust_home = CosignWorkDirectory::create()
            .map_err(|error| format!("Cosign trust cache directory cannot be created: {error}"))?;
        Ok(Self {
            program,
            program_digest,
            key_reference,
            trust_home: Mutex::new(Some(trust_home)),
        })
    }

    pub fn is_ready(&self) -> bool {
        validate_publication_process_host().is_ok()
            && validate_fixed_program(&self.program, &self.program_digest, "Cosign program").is_ok()
            && is_kms_key_reference(&self.key_reference)
    }

    fn command(&self, docker_config: &Path, trust_home: &Path) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .env("DOCKER_CONFIG", docker_config)
            // Sigstore TUF defaults to a cache relative to the user's home.
            .env(COSIGN_HOME_ENV, trust_home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    async fn run_command(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        deadline: Instant,
        configure: impl FnOnce(&mut Command, &CosignWorkDirectory) -> Result<(), CosignSigningError>,
    ) -> Result<(), CosignSigningError> {
        ensure_signing_time(deadline)?;
        let mut cache = timeout_at(deadline, self.trust_home.lock())
            .await
            .map_err(|_| CosignSigningError::TimedOut)?;
        // A ready lock can win a timeout poll after the deadline. Stage
        // credentials only after the actual admission and check the budget
        // against their original expiry, not merely current validity.
        ensure_signing_authority(credentials, deadline)?;
        validate_publication_process_host().map_err(CosignSigningError::Unavailable)?;
        let docker_config =
            credentials.write_cosign_docker_config(&artifact.registry, &artifact.repository)?;
        let trust_home = match cache.take() {
            Some(home) if home.is_usable() => home,
            _ => CosignWorkDirectory::create()
                .map_err(|error| CosignSigningError::Unavailable(error.to_string()))?,
        };
        let mut command = self.command(docker_config.path(), trust_home.path());
        configure(&mut command, &docker_config)?;
        // File staging and hashing count against the original deadline. A
        // queued caller must never rely on a pre-lock binary or lease check.
        validate_fixed_program(&self.program, &self.program_digest, "Cosign program")
            .map_err(CosignSigningError::Unavailable)?;
        ensure_signing_authority(credentials, deadline)?;
        run_cosign(&mut command, deadline).await?;
        ensure_signing_authority(credentials, deadline)?;
        *cache = Some(trust_home);
        Ok(())
    }

    pub async fn sign(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        execution_timeout: Duration,
    ) -> Result<(), CosignSigningError> {
        self.sign_until(artifact, credentials, signing_deadline(execution_timeout)?)
            .await
    }

    pub async fn sign_until(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        deadline: Instant,
    ) -> Result<(), CosignSigningError> {
        artifact
            .validate()
            .map_err(|_| CosignSigningError::Rejected)?;
        self.run_command(artifact, credentials, deadline, |command, directory| {
            command
                .args([
                    "sign",
                    "--yes",
                    COSIGN_OCI_TAGGED_EVIDENCE_FLAG,
                    "--registry-referrers-mode=legacy",
                    "--key",
                    &self.key_reference,
                ])
                // Modern Cosign still needs a bundle output for tag-based evidence.
                .arg("--bundle")
                .arg(directory.path().join("signature.bundle.json"))
                .arg(artifact.canonical());
            Ok(())
        })
        .await
    }

    /// Sign the canonical native-server subject using the deployed KMS key.
    /// The bundle itself is returned for immutable OCI referrer publication;
    /// no mutable Cosign signature tag is involved in this path.
    pub async fn sign_native_server_bundle_until(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        deadline: Instant,
    ) -> Result<Vec<u8>, CosignSigningError> {
        let payload = rustok_modules::native_server_signature_payload(artifact)
            .map_err(|_| CosignSigningError::Rejected)?;
        ensure_signing_authority(credentials, deadline)?;
        let (files, payload_path) = timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                let files = CosignWorkDirectory::create().map_err(|_| {
                    CosignSigningError::Unavailable("could not stage native signature".into())
                })?;
                let payload_path = files.write_file("subject", &payload).map_err(|_| {
                    CosignSigningError::Unavailable("could not stage native subject".into())
                })?;
                Ok::<_, CosignSigningError>((files, payload_path))
            }),
        )
        .await
        .map_err(|_| CosignSigningError::TimedOut)?
        .map_err(|_| CosignSigningError::Unavailable("native staging task failed".into()))??;
        let bundle_path = files.path().join("signature.json");
        self.run_command(artifact, credentials, deadline, |command, _| {
            command
                .args([
                    "sign-blob",
                    "--yes",
                    "--oidc-disable-ambient-providers=true",
                    "--key",
                    &self.key_reference,
                ])
                .arg("--bundle")
                .arg(&bundle_path)
                .arg("--")
                .arg(&payload_path);
            Ok(())
        })
        .await?;
        let limit = rustok_modules::MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES;
        let bytes = timeout_at(deadline, async {
            let metadata = tokio::fs::symlink_metadata(&bundle_path)
                .await
                .map_err(|_| CosignSigningError::Rejected)?;
            if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > limit {
                return Err(CosignSigningError::Rejected);
            }
            let mut bytes = Vec::new();
            tokio::fs::File::open(&bundle_path)
                .await
                .map_err(|_| CosignSigningError::Rejected)?
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| CosignSigningError::Rejected)?;
            Ok(bytes)
        })
        .await
        .map_err(|_| CosignSigningError::TimedOut)??;
        rustok_modules::validate_native_server_signature_bundle(artifact, &bytes)
            .map_err(|_| CosignSigningError::Rejected)?;
        ensure_signing_authority(credentials, deadline)?;
        Ok(bytes)
    }

    /// Creates one signed in-toto attestation for the exact artifact subject.
    /// Cosign constructs the in-toto envelope and binds its subject to the
    /// digest-pinned OCI manifest. SLSA source evidence is therefore reduced
    /// to its validated predicate before it reaches the CLI; CycloneDX is
    /// already a predicate document. The resulting predicate bytes are staged
    /// in a private, create-new temporary file only because Cosign accepts the
    /// predicate through a file path.
    pub async fn attest(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        predicate: CosignAttestationPredicate,
        predicate_bytes: &[u8],
        execution_timeout: Duration,
    ) -> Result<(), CosignSigningError> {
        self.attest_until(
            artifact,
            credentials,
            predicate,
            predicate_bytes,
            signing_deadline(execution_timeout)?,
        )
        .await
    }

    pub(crate) async fn attest_until(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        predicate: CosignAttestationPredicate,
        predicate_bytes: &[u8],
        deadline: Instant,
    ) -> Result<(), CosignSigningError> {
        ensure_signing_time(deadline)?;
        artifact
            .validate()
            .map_err(|_| CosignSigningError::Rejected)?;
        let normalized_predicate = normalize_cosign_predicate(predicate, predicate_bytes)?;
        self.run_command(artifact, credentials, deadline, |command, directory| {
            let predicate_path = directory
                .write_file("predicate.json", &normalized_predicate)
                .map_err(|error| CosignSigningError::Unavailable(error.to_string()))?;
            command
                .args([
                    "attest",
                    "--yes",
                    COSIGN_OCI_TAGGED_EVIDENCE_FLAG,
                    "--key",
                    &self.key_reference,
                    "--type",
                    predicate.cosign_type(),
                    "--predicate",
                ])
                .arg(&predicate_path)
                .arg("--bundle")
                .arg(directory.path().join("attestation.bundle.json"))
                .arg(artifact.canonical());
            Ok(())
        })
        .await
    }
}

fn signing_deadline(execution_timeout: Duration) -> Result<Instant, CosignSigningError> {
    Instant::now()
        .checked_add(execution_timeout)
        .ok_or(CosignSigningError::Rejected)
}

fn ensure_signing_time(deadline: Instant) -> Result<(), CosignSigningError> {
    if Instant::now() >= deadline {
        return Err(CosignSigningError::TimedOut);
    }
    Ok(())
}

fn ensure_signing_authority(
    credentials: &RegistryCredentialLease,
    deadline: Instant,
) -> Result<(), CosignSigningError> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or(CosignSigningError::TimedOut)?;
    credentials.ensure_valid_for(remaining)?;
    ensure_signing_time(deadline)
}

async fn run_cosign(command: &mut Command, deadline: Instant) -> Result<(), CosignSigningError> {
    ensure_signing_time(deadline)?;
    validate_publication_process_host().map_err(CosignSigningError::Unavailable)?;
    #[cfg(any(unix, windows))]
    {
        use rustok_runtime::native_process::OwnedNativeChild;
        let mut child = timeout_at(deadline, OwnedNativeChild::spawn(command))
            .await
            .map_err(|_| CosignSigningError::TimedOut)?
            .map_err(|error| CosignSigningError::Unavailable(error.to_string()))?;
        let error = match timeout_at(deadline, child.wait()).await {
            Ok(Ok(status)) => {
                ensure_signing_time(deadline)?;
                if status.code().is_none() {
                    return Err(CosignSigningError::Unavailable(
                        "Cosign terminated by signal".into(),
                    ));
                }
                return if status.success() {
                    Ok(())
                } else {
                    Err(CosignSigningError::Rejected)
                };
            }
            Ok(Err(error)) => CosignSigningError::Unavailable(error.to_string()),
            Err(_) => CosignSigningError::TimedOut,
        };
        child.terminate().await.map_err(|cleanup| {
            CosignSigningError::Unavailable(format!("Cosign settlement unconfirmed: {cleanup}"))
        })?;
        Err(error)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _command = command;
        Err(CosignSigningError::Unavailable(
            "unsupported publication process host".into(),
        ))
    }
}

/// Produces exactly the JSON predicate accepted by `cosign attest`.
///
/// The isolated build output and the canonical Alloy publication input carry a
/// complete SLSA statement so the source boundary can validate its original
/// payload subject before publication. Passing that complete statement to
/// `cosign attest --predicate` would nest it inside a new statement and lose
/// the expected SLSA shape. Cosign owns the final envelope and OCI-manifest
/// subject, so only the validated SLSA predicate is supplied to it.
fn normalize_cosign_predicate(
    predicate: CosignAttestationPredicate,
    evidence_bytes: &[u8],
) -> Result<Vec<u8>, CosignSigningError> {
    let document: serde_json::Value =
        serde_json::from_slice(evidence_bytes).map_err(|_| CosignSigningError::Rejected)?;
    match predicate {
        CosignAttestationPredicate::SlsaProvenance => {
            if document.get("_type").and_then(serde_json::Value::as_str)
                != Some("https://in-toto.io/Statement/v1")
                || document
                    .get("predicateType")
                    .and_then(serde_json::Value::as_str)
                    != Some(predicate.cosign_type())
                || document
                    .get("subject")
                    .and_then(serde_json::Value::as_array)
                    .is_none_or(Vec::is_empty)
            {
                return Err(CosignSigningError::Rejected);
            }
            let predicate = document
                .get("predicate")
                .filter(|value| value.is_object())
                .ok_or(CosignSigningError::Rejected)?;
            serde_json::to_vec(predicate).map_err(|_| CosignSigningError::Rejected)
        }
        CosignAttestationPredicate::CycloneDx => {
            if document
                .get("bomFormat")
                .and_then(serde_json::Value::as_str)
                != Some("CycloneDX")
                || document
                    .get("specVersion")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(str::is_empty)
            {
                return Err(CosignSigningError::Rejected);
            }
            serde_json::to_vec(&document).map_err(|_| CosignSigningError::Rejected)
        }
    }
}

fn is_kms_key_reference(value: &str) -> bool {
    value.trim() == value
        && !value.is_empty()
        && !value.chars().any(char::is_whitespace)
        && ["awskms://", "azurekms://", "gcpkms://", "hashivault://"]
            .iter()
            .any(|prefix| value.starts_with(prefix) && value.len() > prefix.len())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        COSIGN_HOME_ENV, CosignArtifactSigner, CosignAttestationPredicate, CosignSigningError,
        ensure_signing_time, normalize_cosign_predicate, run_cosign, signing_deadline,
    };

    #[test]
    fn cosign_commands_use_one_private_trust_home_and_separate_docker_configs() {
        use crate::credentials::CosignWorkDirectory;
        use std::{collections::BTreeMap, ffi::OsString};

        let signer = CosignArtifactSigner {
            program: "fixture-cosign".into(),
            program_digest: String::new(),
            key_reference: "awskms://fixture".into(),
            trust_home: tokio::sync::Mutex::new(Some(
                CosignWorkDirectory::create().expect("private trust home"),
            )),
        };
        let home = signer
            .trust_home
            .try_lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .path()
            .to_owned();
        let first = CosignWorkDirectory::create().expect("first command directory");
        let second = CosignWorkDirectory::create().expect("second command directory");
        for directory in [&first, &second] {
            assert_ne!(directory.path(), home);
            let command = signer.command(directory.path(), &home);
            let explicit_env: BTreeMap<OsString, Option<OsString>> = command
                .get_envs()
                .map(|(key, value)| (key.to_owned(), value.map(Into::into)))
                .collect();
            assert_eq!(
                explicit_env,
                BTreeMap::from([
                    (COSIGN_HOME_ENV.into(), Some(home.as_os_str().into())),
                    (
                        "DOCKER_CONFIG".into(),
                        Some(directory.path().as_os_str().into())
                    ),
                ]),
            );
        }
        assert!(home.is_dir());
        drop(signer);
        assert!(!home.exists());
    }

    #[cfg(target_os = "linux")]
    mod actual_commands {
        use super::*;
        use crate::credentials::{CosignWorkDirectory, fixture_lease};
        use rustok_modules::OciArtifactReference;
        use sha2::{Digest, Sha256};
        use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};

        struct Fixture {
            directory: CosignWorkDirectory,
            signer: CosignArtifactSigner,
            artifact: OciArtifactReference,
        }

        impl Fixture {
            fn new() -> Self {
                let directory = CosignWorkDirectory::create().unwrap();
                let root = directory.path().display();
                let script = format!(
                    r#"#!/bin/sh
printf '%s\n%s\n' "$HOME" "$DOCKER_CONFIG" >> '{root}/observed'
if test -f '{root}/residual'; then (sleep 2; touch '{root}/late') & exit 0; fi
if test -f '{root}/block'; then sleep 2; touch '{root}/late'; fi
"#
                );
                let program = directory.write_file("cosign", script.as_bytes()).unwrap();
                fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
                let signer = CosignArtifactSigner::new(
                    program,
                    format!("sha256:{}", hex::encode(Sha256::digest(script.as_bytes()))),
                    "awskms://fixture".into(),
                )
                .unwrap();
                let artifact = OciArtifactReference {
                    registry: "registry.example".into(),
                    repository: "rustok/modules".into(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                };
                Self {
                    directory,
                    signer,
                    artifact,
                }
            }

            fn observed(&self) -> Vec<PathBuf> {
                fs::read_to_string(self.directory.path().join("observed"))
                    .map(|text| text.lines().map(PathBuf::from).collect())
                    .unwrap_or_default()
            }
        }

        #[tokio::test]
        async fn cosign_reuses_only_observed_clean_cache_and_unlinks_credentials() {
            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_secs(30));
            for _ in 0..2 {
                fixture
                    .signer
                    .sign(&fixture.artifact, &lease, Duration::from_secs(5))
                    .await
                    .unwrap();
            }
            let observed = fixture.observed();
            assert_eq!(observed.len(), 4);
            assert_eq!(observed[0], observed[2]);
            assert_ne!(observed[1], observed[3]);
            assert!(observed[0].is_dir());
            assert!(!observed[1].exists());
            assert!(!observed[3].exists());
        }

        #[tokio::test]
        async fn cancellation_revokes_cache_generation_before_next_sign() {
            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_secs(30));
            fs::write(fixture.directory.path().join("block"), b"wait").unwrap();
            let mut signing = Box::pin(fixture.signer.sign(
                &fixture.artifact,
                &lease,
                Duration::from_secs(5),
            ));
            tokio::select! {
                result = &mut signing => panic!("fixture did not stay running: {result:?}"),
                result = tokio::time::timeout(Duration::from_secs(3), async {
                    while fixture.observed().len() < 2 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }) => result.unwrap(),
            }
            drop(signing);
            let old = fixture.observed();
            assert!(fixture.signer.trust_home.try_lock().unwrap().is_none());
            assert!(!old[1].exists());
            fs::remove_file(fixture.directory.path().join("block")).unwrap();
            fixture
                .signer
                .sign(&fixture.artifact, &lease, Duration::from_secs(5))
                .await
                .unwrap();
            let observed = fixture.observed();
            assert_eq!(observed.len(), 4);
            assert_ne!(observed[0], observed[2]);
            assert!(!observed[3].exists());
            tokio::time::sleep(Duration::from_millis(2200)).await;
            assert!(!fixture.directory.path().join("late").exists());
        }

        #[tokio::test]
        async fn timeout_does_not_return_the_cache_generation() {
            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_secs(30));
            fs::write(fixture.directory.path().join("block"), b"wait").unwrap();
            assert!(matches!(
                fixture
                    .signer
                    .sign(&fixture.artifact, &lease, Duration::from_millis(750))
                    .await,
                Err(CosignSigningError::TimedOut)
            ));
            assert!(fixture.signer.trust_home.try_lock().unwrap().is_none());
            let observed = fixture.observed();
            assert_eq!(observed.len(), 2);
            assert!(!observed[1].exists());
        }

        #[tokio::test]
        async fn zero_exit_with_residual_updater_cannot_reuse_cache() {
            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_secs(30));
            fs::write(fixture.directory.path().join("residual"), b"wait").unwrap();
            assert!(matches!(
                fixture
                    .signer
                    .sign(&fixture.artifact, &lease, Duration::from_secs(5))
                    .await,
                Err(CosignSigningError::Unavailable(_))
            ));
            assert!(fixture.signer.trust_home.try_lock().unwrap().is_none());
            let observed = fixture.observed();
            assert_eq!(observed.len(), 2);
            assert!(!observed[1].exists());
        }

        #[tokio::test]
        async fn queued_sign_rechecks_binary_and_credential_authority() {
            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_secs(30));
            let lock = fixture.signer.trust_home.lock().await;
            let mut future = Box::pin(fixture.signer.sign(
                &fixture.artifact,
                &lease,
                Duration::from_secs(5),
            ));
            tokio::select! {
                result = &mut future => panic!("queued sign finished: {result:?}"),
                _ = tokio::time::sleep(Duration::from_millis(30)) => {}
            }
            fs::write(&fixture.signer.program, b"#!/bin/sh\nexit 0\n").unwrap();
            drop(lock);
            assert!(matches!(
                future.await,
                Err(CosignSigningError::Unavailable(_))
            ));
            assert!(fixture.observed().is_empty());

            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_millis(100));
            let lock = fixture.signer.trust_home.lock().await;
            let mut future = Box::pin(fixture.signer.sign(
                &fixture.artifact,
                &lease,
                Duration::from_secs(5),
            ));
            tokio::select! {
                result = &mut future => panic!("queued sign finished: {result:?}"),
                _ = tokio::time::sleep(Duration::from_millis(150)) => {}
            }
            drop(lock);
            assert!(matches!(
                future.await,
                Err(CosignSigningError::Credential(_))
            ));
            assert!(fixture.observed().is_empty());
        }

        #[tokio::test]
        async fn valid_but_insufficient_lease_cannot_launch_cosign() {
            let fixture = Fixture::new();
            let lease = fixture_lease(Duration::from_secs(1));
            assert!(matches!(
                fixture
                    .signer
                    .sign(&fixture.artifact, &lease, Duration::from_secs(5))
                    .await,
                Err(CosignSigningError::Credential(_))
            ));
            assert!(fixture.observed().is_empty());
        }
    }

    #[tokio::test]
    async fn expired_deadline_is_rejected_before_starting_cosign() {
        let deadline = signing_deadline(std::time::Duration::ZERO).expect("deadline");
        assert!(matches!(
            ensure_signing_time(deadline),
            Err(CosignSigningError::TimedOut)
        ));
        let mut command = std::process::Command::new("rustok-test-missing-cosign");
        assert!(matches!(
            run_cosign(&mut command, deadline).await,
            Err(CosignSigningError::TimedOut)
        ));
    }

    #[test]
    fn unrepresentable_signing_timeout_returns_an_error() {
        assert!(matches!(
            signing_deadline(std::time::Duration::MAX),
            Err(CosignSigningError::Rejected)
        ));
    }

    #[test]
    fn kms_reference_must_be_canonical_and_nonempty() {
        assert!(super::is_kms_key_reference("awskms://fixture"));
        for invalid in [
            " awskms://fixture",
            "awskms://fixture ",
            "awskms://",
            "file://fixture",
        ] {
            assert!(!super::is_kms_key_reference(invalid));
        }
    }

    #[test]
    fn attestation_predicates_use_explicit_current_standard_uris() {
        assert_eq!(
            CosignAttestationPredicate::SlsaProvenance.cosign_type(),
            "https://slsa.dev/provenance/v1"
        );
        assert_eq!(
            CosignAttestationPredicate::CycloneDx.cosign_type(),
            "https://cyclonedx.org/bom"
        );
    }

    #[test]
    fn slsa_statement_is_reduced_to_its_predicate_before_cosign_attestation() {
        let source_statement = json!({
            "_type": "https://in-toto.io/Statement/v1",
            "predicateType": "https://slsa.dev/provenance/v1",
            "subject": [{ "digest": { "sha256": "a".repeat(64) } }],
            "predicate": {
                "buildDefinition": { "buildType": "https://rustok.dev/build/test" },
                "runDetails": { "builder": { "id": "https://rustok.dev/builder" } }
            }
        });

        let predicate = normalize_cosign_predicate(
            CosignAttestationPredicate::SlsaProvenance,
            &serde_json::to_vec(&source_statement).expect("statement JSON"),
        )
        .expect("normalized SLSA predicate");
        let predicate: serde_json::Value =
            serde_json::from_slice(&predicate).expect("predicate JSON");

        assert!(predicate.get("_type").is_none());
        assert_eq!(
            predicate["buildDefinition"]["buildType"],
            "https://rustok.dev/build/test"
        );
    }

    #[test]
    fn malformed_slsa_statement_or_cyclonedx_predicate_is_rejected_before_cosign() {
        assert!(
            normalize_cosign_predicate(
                CosignAttestationPredicate::SlsaProvenance,
                br#"{\"predicateType\":\"https://slsa.dev/provenance/v1\",\"predicate\":{}}"#,
            )
            .is_err()
        );
        assert!(
            normalize_cosign_predicate(
                CosignAttestationPredicate::CycloneDx,
                br#"{\"bomFormat\":\"CycloneDX\"}"#,
            )
            .is_err()
        );
    }
}
