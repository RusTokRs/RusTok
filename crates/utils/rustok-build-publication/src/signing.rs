use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rustok_modules::{COSIGN_OCI_TAGGED_EVIDENCE_FLAG, OciArtifactReference};
use thiserror::Error;
use tokio::{
    process::Command,
    sync::Mutex,
    time::{Instant, timeout_at},
};

use crate::credentials::{
    CosignWorkDirectory, RegistryCredentialError, RegistryCredentialLease, validate_fixed_program,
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
    trust_home: CosignWorkDirectory,
    // Do not run multiple TUF updaters against the same cache at once.
    command_lock: Mutex<()>,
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
            trust_home,
            command_lock: Mutex::new(()),
        })
    }

    pub fn is_ready(&self) -> bool {
        validate_fixed_program(&self.program, &self.program_digest, "Cosign program").is_ok()
            && is_kms_key_reference(&self.key_reference)
            && self.trust_home.path().is_dir()
    }

    fn command(&self, docker_config: &Path) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .env("DOCKER_CONFIG", docker_config)
            // Sigstore TUF defaults to a cache relative to the user's home.
            .env(COSIGN_HOME_ENV, self.trust_home.path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        command
    }

    async fn run_command(
        &self,
        command: &mut Command,
        deadline: Instant,
    ) -> Result<(), CosignSigningError> {
        ensure_signing_time(deadline)?;
        let _cache_guard = timeout_at(deadline, self.command_lock.lock())
            .await
            .map_err(|_| CosignSigningError::TimedOut)?;
        run_cosign(command, deadline).await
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

    pub(crate) async fn sign_until(
        &self,
        artifact: &OciArtifactReference,
        credentials: &RegistryCredentialLease,
        deadline: Instant,
    ) -> Result<(), CosignSigningError> {
        ensure_signing_time(deadline)?;
        if !self.is_ready() {
            return Err(CosignSigningError::Unavailable(
                "Cosign deployment identity changed".to_string(),
            ));
        }
        artifact
            .validate()
            .map_err(|_| CosignSigningError::Rejected)?;
        let docker_config =
            credentials.write_cosign_docker_config(&artifact.registry, &artifact.repository)?;
        let mut command = self.command(docker_config.path());
        command
            .args([
                "sign",
                "--yes",
                COSIGN_OCI_TAGGED_EVIDENCE_FLAG,
                "--registry-referrers-mode=legacy",
                "--key",
                &self.key_reference,
            ])
            // Modern Cosign still needs a bundle output when using its signing
            // config, even when the registry representation is tag-based.
            .arg("--bundle")
            .arg(docker_config.path().join("signature.bundle.json"))
            .arg(artifact.canonical());
        self.run_command(&mut command, deadline).await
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
        if !self.is_ready() {
            return Err(CosignSigningError::Unavailable(
                "Cosign deployment identity changed".to_string(),
            ));
        }
        artifact
            .validate()
            .map_err(|_| CosignSigningError::Rejected)?;
        let normalized_predicate = normalize_cosign_predicate(predicate, predicate_bytes)?;
        let docker_config =
            credentials.write_cosign_docker_config(&artifact.registry, &artifact.repository)?;
        let predicate_path = docker_config
            .write_file("predicate.json", &normalized_predicate)
            .map_err(|error| CosignSigningError::Unavailable(error.to_string()))?;
        let mut command = self.command(docker_config.path());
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
            .arg(docker_config.path().join("attestation.bundle.json"))
            .arg(artifact.canonical());
        self.run_command(&mut command, deadline).await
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

async fn run_cosign(command: &mut Command, deadline: Instant) -> Result<(), CosignSigningError> {
    // Validate again after staging: don't launch Cosign on an expired budget.
    ensure_signing_time(deadline)?;
    let status = timeout_at(deadline, command.status())
        .await
        .map_err(|_| CosignSigningError::TimedOut)?
        .map_err(|error| CosignSigningError::Unavailable(error.to_string()))?;
    ensure_signing_time(deadline)?;
    if status.success() {
        Ok(())
    } else {
        Err(CosignSigningError::Rejected)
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
    let value = value.trim();
    !value.is_empty()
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
            trust_home: CosignWorkDirectory::create().expect("private trust home"),
            command_lock: tokio::sync::Mutex::new(()),
        };
        let home = signer.trust_home.path().to_owned();
        let first = CosignWorkDirectory::create().expect("first command directory");
        let second = CosignWorkDirectory::create().expect("second command directory");
        for directory in [&first, &second] {
            assert_ne!(directory.path(), home);
            let command = signer.command(directory.path());
            let explicit_env: BTreeMap<OsString, Option<OsString>> = command
                .as_std()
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

    #[tokio::test]
    async fn expired_deadline_is_rejected_before_starting_cosign() {
        let deadline = signing_deadline(std::time::Duration::ZERO).expect("deadline");
        assert!(matches!(
            ensure_signing_time(deadline),
            Err(CosignSigningError::TimedOut)
        ));
        let mut command = tokio::process::Command::new("rustok-test-missing-cosign");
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
