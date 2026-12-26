use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use rustok_modules::{
    COSIGN_OCI_TAGGED_EVIDENCE_FLAG, TrustAlloyWorkspaceProvenance, TrustEvidenceKind,
    TrustEvidenceReference, TrustVerificationDecision, TrustVerificationError,
    TrustVerificationRequest, TrustVerifier,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;
#[cfg(target_os = "linux")]
use tokio::time::timeout_at;

use crate::{
    CosignExecutionEnvironment, VerificationPolicy, VerificationTrustRoot,
    policy::vulnerability_severity_rank,
};

const REQUIRED_ATTESTATION_TYPES: [&str; 2] = [
    "https://slsa.dev/provenance/v1",
    "https://cyclonedx.org/bom",
];

// Cosign returns the verified JSON, not a caller-selected artifact payload.
// Bound raw bytes before allocation; stderr is discarded, never buffered.
const MAX_SIGNATURE_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_ATTESTATION_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub(crate) enum VerificationAttemptError {
    #[error("configured Cosign candidate did not verify the evidence: {0}")]
    Rejected(String),
    #[error("{0}")]
    Unavailable(String),
}

/// One original request deadline and, for a retiring root, its exact
/// exclusive expiry. A wall-clock rollback cannot extend its sampled
/// monotonic deadline.
#[derive(Clone, Copy)]
pub(crate) struct VerificationWindow {
    deadline: Instant,
    retire_after: Option<u64>,
}

impl VerificationWindow {
    pub(crate) fn new(
        deadline: Instant,
        retire_after: Option<u64>,
    ) -> Result<Self, VerificationAttemptError> {
        let deadline = match retire_after {
            Some(expiry) => {
                let observed = Instant::now();
                let remaining = Duration::from_secs(expiry)
                    .checked_sub(wall_time()?)
                    .filter(|remaining| !remaining.is_zero())
                    .ok_or_else(|| {
                        VerificationAttemptError::Unavailable(
                            "retiring Cosign trust root expired".into(),
                        )
                    })?;
                deadline.min(observed.checked_add(remaining).unwrap_or(deadline))
            }
            None => deadline,
        };
        let window = Self {
            deadline,
            retire_after,
        };
        window.ensure_live()?;
        Ok(window)
    }

    pub(crate) fn ensure_live(self) -> Result<(), VerificationAttemptError> {
        if Instant::now() >= self.deadline {
            return Err(VerificationAttemptError::Unavailable(
                "cosign verification deadline elapsed".into(),
            ));
        }
        if let Some(expiry) = self.retire_after
            && wall_time()? >= Duration::from_secs(expiry)
        {
            return Err(VerificationAttemptError::Unavailable(
                "retiring Cosign trust root expired".into(),
            ));
        }
        Ok(())
    }
}

fn wall_time() -> Result<Duration, VerificationAttemptError> {
    SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| {
        VerificationAttemptError::Unavailable("verification host clock is invalid".into())
    })
}

/// Concrete worker-only Cosign adapter. Values are passed as process arguments,
/// never through a shell; trust-root flags derive exclusively from mounted
/// policy.
pub struct CosignTrustVerifier {
    program: PathBuf,
    program_digest: String,
    policy: VerificationPolicy,
    timeout: Duration,
    environment: CosignExecutionEnvironment,
    trust_home: Mutex<Option<tempfile::TempDir>>,
}

impl std::fmt::Debug for CosignTrustVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CosignTrustVerifier")
            .field("program", &self.program)
            .field("program_digest", &self.program_digest)
            .field("policy", &self.policy)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl CosignTrustVerifier {
    pub fn new(
        policy: VerificationPolicy,
        program: PathBuf,
        program_digest: String,
        timeout: Duration,
        environment: CosignExecutionEnvironment,
    ) -> Result<Self, String> {
        policy.validate()?;
        if !cfg!(target_os = "linux") {
            return Err("Cosign verification requires Linux process-group observation".into());
        }
        if !program.is_absolute()
            || timeout.is_zero()
            || Instant::now().checked_add(timeout).is_none()
        {
            return Err(
                "Cosign program must be absolute and verification deadline finite and positive"
                    .into(),
            );
        }
        validate_program(&program, &program_digest)?;
        let trust_home = new_trust_home()?;
        Ok(Self {
            program,
            program_digest,
            policy,
            timeout,
            environment,
            trust_home: Mutex::new(Some(trust_home)),
        })
    }

    async fn run(
        &self,
        arguments: Vec<String>,
        window: VerificationWindow,
        output_limit: usize,
    ) -> Result<Vec<u8>, VerificationAttemptError> {
        window.ensure_live()?;
        let mut cache = tokio::time::timeout_at(window.deadline, self.trust_home.lock())
            .await
            .map_err(|_| {
                VerificationAttemptError::Unavailable(
                    "Cosign trust cache admission timed out".into(),
                )
            })?;
        window.ensure_live()?;
        // Never return an interrupted child updater's generation to the
        // shared slot. Even if cancellation releases the lock before the
        // original group settles, the next command receives a new path.
        let trust_home = match cache.take() {
            Some(home) if trust_home_is_usable(home.path()) => home,
            _ => new_trust_home().map_err(VerificationAttemptError::Unavailable)?,
        };
        validate_program(&self.program, &self.program_digest).map_err(|_| {
            VerificationAttemptError::Unavailable("Cosign deployment identity changed".into())
        })?;
        let mut command = Command::new(&self.program);
        self.environment.configure(&mut command, trust_home.path());
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        window.ensure_live()?;
        let output = run_owned_verifier(&mut command, window, output_limit).await?;
        window.ensure_live()?;
        *cache = Some(trust_home);
        Ok(output)
    }

    async fn run_signature_verify(
        &self,
        reference: &str,
        flags: &[String],
        window: VerificationWindow,
    ) -> Result<Vec<u8>, VerificationAttemptError> {
        let mut signature = vec![
            "verify".to_string(),
            "--output".to_string(),
            "json".to_string(),
        ];
        signature.extend(flags.iter().cloned());
        signature.push("--".to_string());
        signature.push(reference.to_string());
        self.run(signature, window, MAX_SIGNATURE_OUTPUT_BYTES)
            .await
    }

    async fn run_attestations_verify(
        &self,
        reference: &str,
        flags: &[String],
        window: VerificationWindow,
    ) -> Result<Vec<Vec<u8>>, VerificationAttemptError> {
        let mut attestations = Vec::new();
        for predicate in REQUIRED_ATTESTATION_TYPES {
            let mut command = vec![
                "verify-attestation".to_string(),
                "--type".to_string(),
                predicate.to_string(),
                "--output".to_string(),
                "json".to_string(),
            ];
            command.extend(flags.iter().cloned());
            command.push("--".to_string());
            command.push(reference.to_string());
            attestations.push(
                self.run(command, window, MAX_ATTESTATION_OUTPUT_BYTES)
                    .await?,
            );
        }
        Ok(attestations)
    }

    async fn verify_with_flags(
        &self,
        request: &TrustVerificationRequest,
        trust_root: &VerificationTrustRoot,
        mut flags: Vec<String>,
        window: VerificationWindow,
    ) -> Result<[Vec<u8>; 3], VerificationAttemptError> {
        let reference = request.reference.canonical();
        flags.push(COSIGN_OCI_TAGGED_EVIDENCE_FLAG.to_string());
        if requires_transparency_bundle(trust_root) {
            flags.push("--offline".to_string());
        }

        let signature = self
            .run_signature_verify(&reference, &flags, window)
            .await?;
        validate_signature(&signature, &request.reference.digest)
            .map_err(VerificationAttemptError::Rejected)?;
        let attestations = self
            .run_attestations_verify(&reference, &flags, window)
            .await?;
        let [provenance, sbom]: [Vec<u8>; 2] = attestations.try_into().map_err(|_| {
            VerificationAttemptError::Unavailable(
                "cosign verification returned an invalid evidence set".into(),
            )
        })?;

        let expected_digest = expected_manifest_sha256(&request.reference)
            .map_err(VerificationAttemptError::Rejected)?;
        validate_slsa_with_alloy(
            &provenance,
            expected_digest,
            &self.policy,
            request.expected_alloy_workspace_provenance.as_ref(),
        )
        .map_err(VerificationAttemptError::Rejected)?;
        validate_cyclonedx(&sbom, expected_digest, &self.policy)
            .map_err(VerificationAttemptError::Rejected)?;
        window.ensure_live()?;
        Ok([signature, provenance, sbom])
    }

    async fn verify_keyless_sigstore(
        &self,
        request: &TrustVerificationRequest,
        trust_root: &VerificationTrustRoot,
        allowed_signer_identities: &[String],
        allowed_oidc_issuers: &[String],
        window: VerificationWindow,
    ) -> Result<(String, [Vec<u8>; 3]), VerificationAttemptError> {
        for identity in allowed_signer_identities {
            for issuer in allowed_oidc_issuers {
                window.ensure_live()?;
                let flags = vec![
                    "--certificate-identity".to_string(),
                    identity.clone(),
                    "--certificate-oidc-issuer".to_string(),
                    issuer.clone(),
                ];
                match self
                    .verify_with_flags(request, trust_root, flags, window)
                    .await
                {
                    Ok(evidence) => return Ok((identity.clone(), evidence)),
                    Err(VerificationAttemptError::Rejected(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Err(VerificationAttemptError::Rejected(
            "no configured Cosign signer identity and OIDC issuer verified the artifact".into(),
        ))
    }

    async fn verify_trust_root(
        &self,
        request: &TrustVerificationRequest,
        trust_root: &VerificationTrustRoot,
        window: VerificationWindow,
    ) -> Result<(String, [Vec<u8>; 3]), VerificationAttemptError> {
        match trust_root {
            VerificationTrustRoot::KeylessSigstore {
                allowed_signer_identities,
                allowed_oidc_issuers,
                ..
            } => {
                self.verify_keyless_sigstore(
                    request,
                    trust_root,
                    allowed_signer_identities,
                    allowed_oidc_issuers,
                    window,
                )
                .await
            }
            VerificationTrustRoot::KmsKey {
                key_reference,
                signer_identity,
                ..
            } => {
                let evidence = self
                    .verify_with_flags(
                        request,
                        trust_root,
                        vec!["--key".to_string(), key_reference.clone()],
                        window,
                    )
                    .await?;
                Ok((signer_identity.clone(), evidence))
            }
            VerificationTrustRoot::PrivateKmsKey {
                key_reference,
                signer_identity,
            } => {
                if !self.policy.matches_repository(&request.reference) {
                    return Err(VerificationAttemptError::Rejected(
                        "artifact is outside the private key-only trust repositories".into(),
                    ));
                }
                // Zero Rekor threshold is an explicit private trust decision.
                // It skips only the public transparency log; signature, subject,
                // provenance, SBOM and TLS verification remain mandatory.
                // Only this explicit private trust mode can select the flag.
                let evidence = self
                    .verify_with_flags(
                        request,
                        trust_root,
                        vec![
                            "--key".to_string(),
                            key_reference.clone(),
                            "--rekor-threshold=0".to_string(),
                        ],
                        window,
                    )
                    .await?;
                Ok((signer_identity.clone(), evidence))
            }
        }
    }

    async fn find_verified_trust_root(
        &self,
        request: &TrustVerificationRequest,
        deadline: Instant,
    ) -> Result<(String, [Vec<u8>; 3], VerificationWindow), VerificationAttemptError> {
        let active = VerificationWindow::new(deadline, None)?;
        match self
            .verify_trust_root(request, &self.policy.trust_root.active, active)
            .await
        {
            Ok((signer, evidence)) => return Ok((signer, evidence, active)),
            Err(VerificationAttemptError::Rejected(_)) => {}
            Err(error) => return Err(error),
        }
        // Re-read the wall clock when actually admitting the retiring root,
        // not once at the beginning of the active-root attempt.
        if let Some(retiring) = &self.policy.trust_root.retiring
            && wall_time()? < Duration::from_secs(retiring.retire_after_unix_seconds)
        {
            let window =
                VerificationWindow::new(deadline, Some(retiring.retire_after_unix_seconds))?;
            match self
                .verify_trust_root(request, &retiring.root, window)
                .await
            {
                Ok((signer, evidence)) => return Ok((signer, evidence, window)),
                Err(VerificationAttemptError::Rejected(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(VerificationAttemptError::Rejected(
            "no active or unexpired retiring Cosign trust root verified the artifact".into(),
        ))
    }
}

pub(crate) fn new_trust_home() -> Result<tempfile::TempDir, String> {
    // Do not consume ambient TMPDIR or rely on mkdir's default mode.
    // Set the mode on creation, not after exposing a directory to peers.
    let mut builder = tempfile::Builder::new();
    builder.prefix("rustok-verification-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let home = builder
        .tempdir_in("/tmp")
        .map_err(|_| "could not create private Cosign trust cache".to_string())?;
    if !trust_home_is_usable(home.path()) {
        return Err("Cosign trust cache permissions are not private and usable".into());
    }
    Ok(home)
}

fn trust_home_is_usable(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::symlink_metadata(path).is_ok_and(|metadata| {
            metadata.is_dir() && metadata.permissions().mode() & 0o777 == 0o700
        })
    }
    #[cfg(not(unix))]
    {
        let _path = path;
        false
    }
}

pub(crate) fn validate_program(program: &std::path::Path, digest: &str) -> Result<(), String> {
    rustok_runtime::verify_native_artifact_digest(program, digest)
        .map_err(|error| format!("Cosign deployment identity is invalid: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::symlink_metadata(program).map_err(|error| error.to_string())?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.permissions().mode() & 0o111 == 0
        {
            return Err("Cosign program must be an executable regular file".into());
        }
    }
    Ok(())
}

pub(crate) async fn run_owned_verifier(
    command: &mut Command,
    window: VerificationWindow,
    output_limit: usize,
) -> Result<Vec<u8>, VerificationAttemptError> {
    window.ensure_live()?;
    #[cfg(target_os = "linux")]
    {
        use rustok_runtime::native_process::OwnedNativeChild;
        use tokio::io::AsyncReadExt;

        if output_limit == 0 {
            return Err(VerificationAttemptError::Unavailable(
                "invalid Cosign output limit".into(),
            ));
        }
        let mut child = timeout_at(window.deadline, OwnedNativeChild::spawn(command))
            .await
            .map_err(|_| {
                VerificationAttemptError::Unavailable("cosign launch deadline elapsed".into())
            })?
            .map_err(|_| {
                VerificationAttemptError::Unavailable("could not start or settle Cosign".into())
            })?;
        let result = async {
            let mut stdout = child.take_stdout().ok_or_else(|| {
                VerificationAttemptError::Unavailable("cosign stdout unavailable".into())
            })?;
            let read = async {
                let mut output = Vec::new();
                let mut buffer = [0_u8; 8192];
                loop {
                    let count = stdout.read(&mut buffer).await.map_err(|_| {
                        VerificationAttemptError::Unavailable(
                            "could not read Cosign evidence".into(),
                        )
                    })?;
                    if count == 0 {
                        return Ok(output);
                    }
                    if count > output_limit.saturating_sub(output.len()) {
                        return Err(VerificationAttemptError::Unavailable(
                            "cosign evidence output exceeds limit".into(),
                        ));
                    }
                    output.extend_from_slice(&buffer[..count]);
                }
            };
            // Keep the original leader pinned while the bounded output is
            // read; a residual member holding stdout cannot hide after reap.
            let (output, ()) = timeout_at(window.deadline, async {
                tokio::try_join!(read, async {
                    child.observe_exit().await.map_err(|_| {
                        VerificationAttemptError::Unavailable(
                            "cosign process-group settlement failed".into(),
                        )
                    })
                })
            })
            .await
            .map_err(|_| {
                VerificationAttemptError::Unavailable("cosign verification timed out".into())
            })??;
            let status = timeout_at(window.deadline, child.wait())
                .await
                .map_err(|_| {
                    VerificationAttemptError::Unavailable("cosign verification timed out".into())
                })?
                .map_err(|_| {
                    VerificationAttemptError::Unavailable("cosign process settlement failed".into())
                })?;
            window.ensure_live()?;
            if status.code().is_none() {
                return Err(VerificationAttemptError::Unavailable(
                    "cosign terminated by signal".into(),
                ));
            }
            if !status.success() {
                // An ordinary unsuccessful CLI status may be a trust mismatch
                // or an outage; fall back only within the same bounded window.
                return Err(VerificationAttemptError::Rejected(
                    "cosign command did not verify".into(),
                ));
            }
            Ok(output)
        }
        .await;
        if result.is_err() {
            child.terminate().await.map_err(|_| {
                VerificationAttemptError::Unavailable("cosign forced settlement unconfirmed".into())
            })?;
        }
        result
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (command, output_limit);
        Err(VerificationAttemptError::Unavailable(
            "Cosign verification requires Linux".into(),
        ))
    }
}

fn validate_signature(output: &[u8], expected_digest: &str) -> Result<(), String> {
    let signatures: Vec<Value> = serde_json::from_slice(output)
        .map_err(|_| "cosign signature evidence is not a JSON array".to_string())?;
    if signatures.is_empty()
        || !signatures.iter().all(|signature| {
            signature
                .pointer("/critical/image/docker-manifest-digest")
                .and_then(Value::as_str)
                == Some(expected_digest)
        })
    {
        return Err("cosign signature evidence does not bind the requested OCI manifest".into());
    }
    Ok(())
}

fn attestation_statements(output: &[u8]) -> Result<Vec<Value>, String> {
    let records = serde_json::Deserializer::from_slice(output)
        .into_iter::<Value>()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "cosign attestation output is not JSON".to_string())?;
    let records = records.into_iter().flat_map(|record| match record {
        Value::Array(records) => records,
        record => vec![record],
    });
    let mut statements = Vec::new();
    for record in records {
        let payload = record
            .get("payload")
            .or_else(|| record.get("Payload"))
            .and_then(Value::as_str)
            .ok_or_else(|| "cosign attestation payload is missing".to_string())?;
        let bytes = STANDARD
            .decode(payload)
            .map_err(|_| "cosign attestation payload is not base64".to_string())?;
        let statement = serde_json::from_slice(&bytes)
            .map_err(|_| "in-toto statement is not JSON".to_string())?;
        statements.push(statement);
    }
    if statements.is_empty() {
        return Err("cosign returned no verified attestations".to_string());
    }
    Ok(statements)
}

/// Cosign's `attest` command creates the in-toto statement itself and binds its
/// subject to the resolved OCI manifest. The descriptor payload digest is
/// separately re-fetched and revalidated by the owner before this verifier is
/// invoked; it must not be substituted for the attestation subject.
fn expected_manifest_sha256(
    reference: &rustok_modules::OciArtifactReference,
) -> Result<&str, String> {
    reference
        .digest
        .strip_prefix("sha256:")
        .filter(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
        .ok_or_else(|| "OCI manifest digest must be sha256".to_string())
}

fn verified_evidence_reference(
    subject: &str,
    kind: TrustEvidenceKind,
    fragment: &str,
    bytes: &[u8],
) -> TrustEvidenceReference {
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(bytes)));
    TrustEvidenceReference {
        kind,
        reference: format!("oci://{subject}#{fragment}?verified-evidence={digest}"),
        digest,
    }
}

/// Cosign's pinned tagged-evidence path produces an in-toto Statement v0.1
/// envelope even for a SLSA Provenance v1 predicate (verified with Cosign
/// v3.1.7). Both known statement envelope versions carry the same subject,
/// predicateType and predicate fields checked below. This does not accept
/// older SLSA predicates, arbitrary statement types, or unverified evidence.
fn recognized_cosign_statement(statement: &Value) -> bool {
    matches!(
        statement.get("_type").and_then(Value::as_str),
        Some("https://in-toto.io/Statement/v1" | "https://in-toto.io/Statement/v0.1")
    )
}

fn subject_matches(statement: &Value, expected_digest: &str) -> bool {
    statement
        .get("subject")
        .and_then(Value::as_array)
        .is_some_and(|subjects| {
            subjects.iter().any(|subject| {
                subject.pointer("/digest/sha256").and_then(Value::as_str) == Some(expected_digest)
            })
        })
}

fn allowed(values: &[String], actual: &str) -> bool {
    values.iter().any(|value| value == actual)
}

fn validate_slsa_with_alloy(
    output: &[u8],
    expected_digest: &str,
    policy: &VerificationPolicy,
    expected_alloy_workspace_provenance: Option<&TrustAlloyWorkspaceProvenance>,
) -> Result<(), String> {
    if expected_alloy_workspace_provenance.is_some_and(|binding| !binding.validate()) {
        return Err("Alloy workspace provenance binding is invalid".to_string());
    }
    let accepted = attestation_statements(output)?
        .into_iter()
        .any(|statement| {
            let builder = statement
                .pointer("/predicate/runDetails/builder/id")
                .and_then(Value::as_str);
            let build_type = statement
                .pointer("/predicate/buildDefinition/buildType")
                .and_then(Value::as_str);
            let source = statement
                .pointer("/predicate/buildDefinition/externalParameters/source/uri")
                .and_then(Value::as_str);
            let source_ref = statement
                .pointer("/predicate/buildDefinition/externalParameters/source/ref")
                .and_then(Value::as_str);
            recognized_cosign_statement(&statement)
                && statement.get("predicateType").and_then(Value::as_str)
                    == Some("https://slsa.dev/provenance/v1")
                && subject_matches(&statement, expected_digest)
                && builder.is_some_and(|value| allowed(&policy.allowed_builders, value))
                && build_type.is_some_and(|value| allowed(&policy.allowed_build_types, value))
                && source.is_some_and(|value| allowed(&policy.allowed_source_repositories, value))
                && source_ref.is_some_and(|value| allowed(&policy.allowed_source_refs, value))
                && expected_alloy_workspace_provenance
                    .is_none_or(|binding| alloy_workspace_provenance_matches(&statement, binding))
        });
    accepted.then_some(()).ok_or_else(|| {
        "SLSA provenance does not satisfy subject, builder, build-type, or source policy"
            .to_string()
    })
}

fn alloy_workspace_provenance_matches(
    statement: &Value,
    expected: &TrustAlloyWorkspaceProvenance,
) -> bool {
    let Some(rustok) = statement
        .pointer("/predicate/buildDefinition/externalParameters/rustok")
        .and_then(Value::as_object)
    else {
        return false;
    };
    let tenant_id = expected.alloy_tenant_id.to_string();
    let script_id = expected.alloy_script_id.to_string();
    rustok.get("artifactOrigin").and_then(Value::as_str) == Some("alloy_authored")
        && rustok.get("requestId").and_then(Value::as_str) == Some(expected.request_id.as_str())
        && rustok.get("alloyTenantId").and_then(Value::as_str) == Some(tenant_id.as_str())
        && rustok.get("alloyScriptId").and_then(Value::as_str) == Some(script_id.as_str())
        && rustok.get("sourceRevision").and_then(Value::as_u64)
            == Some(u64::from(expected.source_revision))
        && rustok.get("sourceDigest").and_then(Value::as_str)
            == Some(expected.source_digest.as_str())
        && rustok.get("reviewDigest").and_then(Value::as_str)
            == Some(expected.review_digest.as_str())
        && rustok.get("descriptorDigest").and_then(Value::as_str)
            == Some(expected.descriptor_digest.as_str())
        && rustok.get("workspaceEntrypoint").and_then(Value::as_str)
            == Some(expected.workspace_entrypoint.as_str())
}

fn licensed_component(component: &Value, policy: &VerificationPolicy) -> bool {
    let licensed = component
        .get("licenses")
        .and_then(Value::as_array)
        .is_some_and(|licenses| {
            !licenses.is_empty()
                && licenses.iter().all(|entry| {
                    entry
                        .get("license")
                        .and_then(|license| license.get("id").or_else(|| license.get("name")))
                        .and_then(Value::as_str)
                        .is_some_and(|license| allowed(&policy.allowed_licenses, license))
                })
        });
    // CycloneDX components can nest other components. Never ignore nested
    // declarations or interpret a malformed component array as absent.
    licensed
        && match component.get("components") {
            None => true,
            Some(Value::Array(children)) => children
                .iter()
                .all(|child| licensed_component(child, policy)),
            Some(_) => false,
        }
}

fn component_licenses_are_allowed(bom: &Value, policy: &VerificationPolicy) -> bool {
    let mut has_component = false;
    if let Some(metadata) = bom.get("metadata") {
        if !metadata.is_object() {
            return false;
        }
        if let Some(component) = metadata.get("component") {
            if !licensed_component(component, policy) {
                return false;
            }
            has_component = true;
        }
    }
    if let Some(components) = bom.get("components") {
        let Some(components) = components.as_array() else {
            return false;
        };
        if !components
            .iter()
            .all(|component| licensed_component(component, policy))
        {
            return false;
        }
        has_component |= !components.is_empty();
    }
    has_component
}

fn vulnerabilities_are_within_policy(bom: &Value, maximum: &str) -> bool {
    let Some(maximum) = vulnerability_severity_rank(maximum) else {
        return false;
    };
    match bom.get("vulnerabilities") {
        None => true, // A valid BOM may report no vulnerabilities.
        Some(Value::Array(vulnerabilities)) => vulnerabilities.iter().all(|vulnerability| {
            vulnerability
                .get("ratings")
                .and_then(Value::as_array)
                .is_some_and(|ratings| {
                    !ratings.is_empty()
                        && ratings.iter().all(|rating| {
                            rating
                                .get("severity")
                                .and_then(Value::as_str)
                                .and_then(vulnerability_severity_rank)
                                .is_some_and(|severity| severity <= maximum)
                        })
                })
        }),
        Some(_) => false,
    }
}

fn validate_cyclonedx(
    output: &[u8],
    expected_digest: &str,
    policy: &VerificationPolicy,
) -> Result<(), String> {
    let accepted = attestation_statements(output)?
        .into_iter()
        .any(|statement| {
            let bom = statement
                .pointer("/predicate/bom")
                .unwrap_or_else(|| statement.get("predicate").unwrap_or(&Value::Null));
            recognized_cosign_statement(&statement)
                && statement.get("predicateType").and_then(Value::as_str)
                    == Some("https://cyclonedx.org/bom")
                && subject_matches(&statement, expected_digest)
                && bom.get("bomFormat").and_then(Value::as_str) == Some("CycloneDX")
                && bom
                    .get("specVersion")
                    .and_then(Value::as_str)
                    .is_some_and(|version| {
                        allowed(&policy.allowed_cyclonedx_spec_versions, version)
                    })
                && component_licenses_are_allowed(bom, policy)
                && vulnerabilities_are_within_policy(bom, &policy.maximum_vulnerability_severity)
        });
    accepted.then_some(()).ok_or_else(|| {
        "CycloneDX SBOM does not satisfy subject, schema, license, or vulnerability policy"
            .to_string()
    })
}

#[async_trait]
impl TrustVerifier for CosignTrustVerifier {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        let deadline = Instant::now().checked_add(self.timeout).ok_or_else(|| {
            TrustVerificationError::Unavailable("verification deadline exceeds clock range".into())
        })?;
        self.policy
            .validate()
            .map_err(TrustVerificationError::InvalidRequest)?;
        if request.trust_policy_revision != self.policy.trust_policy_revision
            || request.capability_policy_revision != self.policy.capability_policy_revision
            || request.reference.validate().is_err()
            || !self.policy.matches_repository(&request.reference)
            || request.descriptor.validate().is_err()
            || request.reference.registry.starts_with('-')
            || !request
                .reference
                .registry
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
            || request
                .expected_alloy_workspace_provenance
                .as_ref()
                .is_some_and(|binding| !binding.validate())
        {
            return Err(TrustVerificationError::InvalidRequest(
                "invalid verification request or policy revision".into(),
            ));
        }
        let (signer_identity, verified_evidence, window) = self
            .find_verified_trust_root(&request, deadline)
            .await
            .map_err(|error| TrustVerificationError::Unavailable(error.to_string()))?;
        let evidence =
            build_evidence_references(&request.reference.canonical(), &verified_evidence);
        window
            .ensure_live()
            .map_err(|error| TrustVerificationError::Unavailable(error.to_string()))?;
        if !evidence.iter().all(TrustEvidenceReference::validate) {
            return Err(TrustVerificationError::InvalidRequest(
                "verified evidence reference exceeds owner contract".into(),
            ));
        }
        Ok(TrustVerificationDecision {
            signer_identity,
            trust_policy_revision: request.trust_policy_revision,
            capability_policy_revision: request.capability_policy_revision,
            signature_verified: true,
            provenance_verified: true,
            sbom_verified: true,
            license_policy_verified: true,
            vulnerability_policy_verified: true,
            evidence,
        })
    }
}

fn build_evidence_references(
    reference: &str,
    verified_evidence: &[Vec<u8>; 3],
) -> Vec<TrustEvidenceReference> {
    [
        (
            TrustEvidenceKind::Signature,
            "cosign-signature",
            &verified_evidence[0],
        ),
        (
            TrustEvidenceKind::Provenance,
            "slsa-provenance",
            &verified_evidence[1],
        ),
        (
            TrustEvidenceKind::Sbom,
            "cyclonedx-sbom",
            &verified_evidence[2],
        ),
    ]
    .into_iter()
    .map(|(kind, fragment, bytes)| verified_evidence_reference(reference, kind, fragment, bytes))
    .collect()
}

fn requires_transparency_bundle(trust_root: &VerificationTrustRoot) -> bool {
    match trust_root {
        VerificationTrustRoot::KeylessSigstore {
            require_transparency_bundle,
            ..
        }
        | VerificationTrustRoot::KmsKey {
            require_transparency_bundle,
            ..
        } => *require_transparency_bundle,
        VerificationTrustRoot::PrivateKmsKey { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;

    use super::{
        REQUIRED_ATTESTATION_TYPES, attestation_statements, expected_manifest_sha256,
        validate_cyclonedx, validate_slsa_with_alloy, verified_evidence_reference,
    };
    use crate::{VerificationPolicy, VerificationTrustRoot, VerificationTrustRoots};
    use rustok_modules::{
        ALLOY_WORKSPACE_PUBLICATION_BUILD_TYPE, ALLOY_WORKSPACE_PUBLICATION_BUILDER_ID,
        ALLOY_WORKSPACE_PUBLICATION_SOURCE_REF, ALLOY_WORKSPACE_PUBLICATION_SOURCE_URI,
        OciArtifactReference, TrustAlloyWorkspaceProvenance, TrustEvidenceKind,
    };
    use uuid::Uuid;

    const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn successful_signature_output_must_bind_the_exact_manifest() {
        let digest = format!("sha256:{DIGEST}");
        let valid = json!([{"critical":{"image":{"docker-manifest-digest":digest}}}]);
        assert!(super::validate_signature(&serde_json::to_vec(&valid).unwrap(), &digest).is_ok());
        for invalid in [
            json!([]),
            json!([{}]),
            json!([{"critical":{"image":{"docker-manifest-digest":format!("sha256:{}", "b".repeat(64))}}}]),
        ] {
            assert!(
                super::validate_signature(&serde_json::to_vec(&invalid).unwrap(), &digest).is_err()
            );
        }
        assert!(super::validate_signature(b"", &digest).is_err());
    }

    #[cfg(target_os = "linux")]
    mod processes {
        use super::*;
        use crate::VerificationRetiringTrustRoot;
        use crate::cosign::{
            CosignTrustVerifier, VerificationAttemptError, VerificationWindow, run_owned_verifier,
            wall_time,
        };
        use rustok_modules::{TrustVerificationRequest, TrustVerifier};
        use sha2::{Digest, Sha256};
        use std::{
            fs,
            os::unix::fs::PermissionsExt,
            path::Path,
            process::{Command, Stdio},
            time::Duration,
        };
        use tokio::time::Instant;

        fn shell(script: &str, directory: &Path) -> Command {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", script])
                .current_dir(directory)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            command
        }

        fn window(budget: Duration) -> VerificationWindow {
            VerificationWindow::new(Instant::now() + budget, None).unwrap()
        }

        #[tokio::test]
        async fn bounded_output_and_residual_group_cannot_produce_evidence() {
            let dir = tempfile::tempdir().unwrap();
            let mut command = shell("head -c 64 /dev/zero", dir.path());
            assert_eq!(
                run_owned_verifier(&mut command, window(Duration::from_secs(3)), 64)
                    .await
                    .unwrap()
                    .len(),
                64
            );
            let mut command = shell("head -c 65 /dev/zero", dir.path());
            assert!(
                matches!(run_owned_verifier(&mut command, window(Duration::from_secs(3)), 64).await,
                Err(VerificationAttemptError::Unavailable(error)) if error.contains("output exceeds"))
            );
            let mut command = shell(
                "(sleep 2; touch late) & printf evidence; exit 0",
                dir.path(),
            );
            assert!(
                matches!(run_owned_verifier(&mut command, window(Duration::from_secs(5)), 64).await,
                Err(VerificationAttemptError::Unavailable(error)) if error.contains("settlement"))
            );
            tokio::time::sleep(Duration::from_millis(2200)).await;
            assert!(!dir.path().join("late").exists());
        }

        #[tokio::test]
        async fn cancellation_and_timeout_stop_original_group() {
            let dir = tempfile::tempdir().unwrap();
            let mut command = shell("sleep 2; touch timed-out-late", dir.path());
            assert!(
                run_owned_verifier(&mut command, window(Duration::from_millis(500)), 64)
                    .await
                    .is_err()
            );
            let mut command = shell("touch started; sleep 2; touch cancelled-late", dir.path());
            let mut future = Box::pin(run_owned_verifier(
                &mut command,
                window(Duration::from_secs(5)),
                64,
            ));
            tokio::select! {
                result = &mut future => panic!("fixture did not stay running: {result:?}"),
                result = tokio::time::timeout(Duration::from_secs(3), async {
                    while !dir.path().join("started").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }) => result.unwrap(),
            }
            drop(future);
            tokio::time::sleep(Duration::from_millis(2200)).await;
            assert!(!dir.path().join("timed-out-late").exists());
            assert!(!dir.path().join("cancelled-late").exists());
        }

        fn request() -> TrustVerificationRequest {
            let request: TrustVerificationRequest = serde_json::from_value(json!({
                "reference":{"registry":"registry.example","repository":"modules/sample","digest":format!("sha256:{DIGEST}")},
                "descriptor":{"schema_version":rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,"slug":"sample_mod","version":"1.0.0","payload_kind":"wasm_component","module_kind":"optional","runtime_abi":"rustok:module/runtime@1","platform_compatibility":"*","entrypoint":"sample.wasm","artifact_digest":format!("sha256:{DIGEST}")},
                "trust_policy_revision":1,"capability_policy_revision":1,
                "expected_alloy_workspace_provenance":null,
            })).unwrap();
            request
                .descriptor
                .validate()
                .expect("owner-valid descriptor fixture");
            request
        }

        fn rotating_policy(expiry: u64) -> VerificationPolicy {
            let mut policy = policy();
            policy.trust_root.active = VerificationTrustRoot::KmsKey {
                key_reference: "awskms://active".into(),
                signer_identity: "shared-signer".into(),
                require_transparency_bundle: true,
            };
            policy.trust_root.retiring = Some(VerificationRetiringTrustRoot {
                root: VerificationTrustRoot::KmsKey {
                    key_reference: "awskms://retiring".into(),
                    signer_identity: "shared-signer".into(),
                    require_transparency_bundle: true,
                },
                retire_after_unix_seconds: expiry,
            });
            policy
        }

        struct Fixture {
            dir: tempfile::TempDir,
            verifier: CosignTrustVerifier,
            program: std::path::PathBuf,
        }

        impl Fixture {
            fn new(policy: VerificationPolicy, budget: Duration, prefix: &str) -> Self {
                let dir = tempfile::tempdir().unwrap();
                let root = dir.path().display();
                // Fake local Cosign CLI: authentic output shape, no network.
                let script = format!(
                    r#"#!/bin/sh
printf '%s\n' "$*" >> '{root}/calls'
printf '%s\n' "$HOME" >> '{root}/homes'
[ "$PWD" = "$HOME" ] && [ "$TUF_ROOT" = "$HOME/.sigstore/root" ] || exit 9
{prefix}
case "$1" in
verify) /bin/cat '{root}/signature.json';;
verify-attestation) case "$*" in
*https://slsa.dev/provenance/v1*) /bin/cat '{root}/slsa.json';;
*https://cyclonedx.org/bom*) /bin/cat '{root}/sbom.json';;
*) exit 8;;
esac;;
*) exit 8;;
esac
"#
                );
                let program = dir.path().join("cosign");
                fs::write(&program, script.as_bytes()).unwrap();
                fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
                fs::write(
                    dir.path().join("signature.json"),
                    serde_json::to_vec(&json!([{
                        "critical":{"image":{"docker-manifest-digest":format!("sha256:{DIGEST}")}}
                    }]))
                    .unwrap(),
                )
                .unwrap();
                fs::write(
                    dir.path().join("slsa.json"),
                    cosign_output(include_str!("../fixtures/slsa-statement.json")),
                )
                .unwrap();
                fs::write(
                    dir.path().join("sbom.json"),
                    cosign_output(include_str!("../fixtures/cyclonedx-statement.json")),
                )
                .unwrap();
                let verifier = CosignTrustVerifier::new(
                    policy,
                    program.clone(),
                    format!("sha256:{}", hex::encode(Sha256::digest(script.as_bytes()))),
                    budget,
                    crate::CosignExecutionEnvironment::default(),
                )
                .unwrap();
                Self {
                    dir,
                    verifier,
                    program,
                }
            }

            fn calls(&self) -> String {
                fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
            }
        }

        #[tokio::test]
        async fn repository_routes_isolate_roots_revisions_evidence_and_cosign_homes() {
            let mut private = policy();
            private.trust_root.active = VerificationTrustRoot::PrivateKmsKey {
                key_reference: "/mounted/private.pub".into(),
                signer_identity: "private-release".into(),
            };
            let mut public = policy();
            public.repositories[0].repository = "marketplace/sample".into();
            public.trust_policy_revision = 2;
            public.capability_policy_revision = 3;
            public.trust_root.active = VerificationTrustRoot::KmsKey {
                key_reference: "/mounted/marketplace.pub".into(),
                signer_identity: "marketplace-release".into(),
                require_transparency_bundle: true,
            };
            let mut restricted = public.clone();
            restricted.repositories[0].repository = "marketplace/restricted".into();
            restricted.allowed_licenses = vec!["MIT".into()];

            let mut fixtures = Vec::new();
            let router =
                crate::VerificationRouter::new(vec![private, public, restricted], |policy| {
                    let Fixture { dir, verifier, .. } =
                        Fixture::new(policy, Duration::from_secs(5), "");
                    fixtures.push(dir);
                    Ok(verifier)
                })
                .unwrap();
            let calls = |index: usize| {
                fs::read_to_string(fixtures[index].path().join("calls")).unwrap_or_default()
            };
            let homes = |index: usize| {
                fs::read_to_string(fixtures[index].path().join("homes")).unwrap_or_default()
            };

            let mut unknown = request();
            unknown.reference.repository = "modules/sample/other".into();
            assert!(router.verify(unknown).await.is_err());
            let mut wrong_revision = request();
            wrong_revision.reference.repository = "marketplace/sample".into();
            assert!(router.verify(wrong_revision).await.is_err());
            assert!((0..3).all(|index| calls(index).is_empty()));

            let private_request = request();
            let decision = router.verify(private_request.clone()).await.unwrap();
            assert!(decision.admitted_for(&private_request));
            assert_eq!(decision.signer_identity, "private-release");
            assert_eq!(calls(0).lines().count(), 3);
            assert!(
                calls(0)
                    .lines()
                    .all(|line| line.contains("--rekor-threshold=0"))
            );

            let mut public_request = request();
            public_request.reference.repository = "marketplace/sample".into();
            public_request.trust_policy_revision = 2;
            public_request.capability_policy_revision = 3;
            let decision = router.verify(public_request.clone()).await.unwrap();
            assert!(decision.admitted_for(&public_request));
            assert_eq!(decision.signer_identity, "marketplace-release");
            assert_eq!(calls(1).lines().count(), 3);
            assert!(calls(1).lines().all(|line| line.contains("--offline")
                && !line.contains("--rekor-threshold")
                && line.contains("/mounted/marketplace.pub")));
            assert_ne!(homes(0).lines().next(), homes(1).lines().next());

            // Apache-2.0 in the signed fixture is permitted by the first
            // policies but denied by this route. Neither successful route
            // may be retried after the local evidence rejection.
            let mut rejected = public_request;
            rejected.reference.repository = "marketplace/restricted".into();
            assert!(router.verify(rejected).await.is_err());
            assert_eq!(calls(2).lines().count(), 3);
            assert_eq!(calls(0).lines().count(), 3);
            assert_eq!(calls(1).lines().count(), 3);
        }

        #[tokio::test]
        async fn private_key_only_flags_require_exact_repository_before_any_cosign_execution() {
            let mut private = policy();
            private.trust_root.active = VerificationTrustRoot::PrivateKmsKey {
                key_reference: "/mounted/private.pub".into(),
                signer_identity: "private-release".into(),
            };
            let fixture = Fixture::new(private, Duration::from_secs(5), "");
            let mut unrelated = request();
            unrelated.reference.repository = "modules/sample/other".into();
            assert!(fixture.verifier.verify(unrelated).await.is_err());
            assert!(fixture.calls().is_empty());
            assert!(
                fixture
                    .verifier
                    .verify(request())
                    .await
                    .unwrap()
                    .admitted_for(&request())
            );
            let calls = fixture.calls();
            assert_eq!(calls.lines().count(), 3);
            assert!(
                calls
                    .lines()
                    .all(|line| line.contains("--rekor-threshold=0")
                        && line.contains("--key /mounted/private.pub"))
            );

            let ordinary = Fixture::new(policy(), Duration::from_secs(5), "");
            assert!(
                ordinary
                    .verifier
                    .verify(request())
                    .await
                    .unwrap()
                    .admitted_for(&request())
            );
            assert_eq!(ordinary.calls().lines().count(), 3);
            assert!(!ordinary.calls().contains("--rekor-threshold"));
        }

        #[tokio::test]
        async fn bounded_explicit_root_fallback_accepts_only_exact_verified_outputs() {
            let fixture = Fixture::new(
                rotating_policy(wall_time().unwrap().as_secs() + 60),
                Duration::from_secs(5),
                r#"case "$*" in *awskms://active*) exit 1;; esac"#,
            );
            let decision = fixture.verifier.verify(request()).await.unwrap();
            assert!(decision.admitted_for(&request()));
            let calls = fixture.calls();
            assert_eq!(calls.lines().count(), 4);
            let homes = fs::read_to_string(fixture.dir.path().join("homes")).unwrap();
            let homes: Vec<_> = homes.lines().collect();
            assert_eq!(homes.len(), 4);
            assert_ne!(homes[0], homes[1]);
            assert_eq!(homes[1], homes[2]);
            assert_eq!(homes[2], homes[3]);
            assert_eq!(
                calls
                    .lines()
                    .filter(|line| line.contains("awskms://active"))
                    .count(),
                1
            );
            assert_eq!(
                calls
                    .lines()
                    .filter(|line| line.contains("awskms://retiring"))
                    .count(),
                3
            );
            assert!(
                calls
                    .lines()
                    .all(|line| line.contains(" -- registry.example/modules/sample@sha256:"))
            );
        }

        #[tokio::test]
        async fn clean_commands_reuse_private_home_and_cancelled_generation_is_abandoned() {
            let fixture = Fixture::new(
                policy(),
                Duration::from_secs(5),
                r#"if [ ! -e "${0%/*}/started" ]; then
                    /bin/touch "${0%/*}/started"
                    /bin/sleep 20
                fi"#,
            );
            let mut pending = Box::pin(fixture.verifier.verify(request()));
            tokio::select! {
                result = &mut pending => panic!("fixture exited before cancellation: {result:?}"),
                result = tokio::time::timeout(Duration::from_secs(3), async {
                    while !fixture.dir.path().join("started").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }) => result.unwrap(),
            }
            let first = fs::read_to_string(fixture.dir.path().join("homes")).unwrap();
            let first = first.trim();
            assert_eq!(
                fs::metadata(first).unwrap().permissions().mode() & 0o777,
                0o700
            );
            drop(pending);
            assert!(
                fixture
                    .verifier
                    .verify(request())
                    .await
                    .unwrap()
                    .admitted_for(&request())
            );
            let homes = fs::read_to_string(fixture.dir.path().join("homes")).unwrap();
            let homes: Vec<_> = homes.lines().collect();
            assert_eq!(homes.len(), 4);
            assert_ne!(homes[0], homes[1]);
            assert_eq!(homes[1], homes[2]);
            assert_eq!(homes[2], homes[3]);
        }

        #[tokio::test]
        async fn cache_queue_respects_original_deadline_without_launching() {
            let fixture = Fixture::new(policy(), Duration::from_millis(200), "");
            let guard = fixture.verifier.trust_home.lock().await;
            assert!(fixture.verifier.verify(request()).await.is_err());
            assert!(fixture.calls().is_empty());
            drop(guard);
        }

        #[tokio::test]
        async fn retiring_root_cannot_finish_after_expiry_even_with_same_signer_identity() {
            let fixture = Fixture::new(
                rotating_policy(wall_time().unwrap().as_secs() + 3),
                Duration::from_secs(5),
                r#"case "$*" in *awskms://active*) exit 1;; *awskms://retiring*) sleep 4;; esac"#,
            );
            assert!(fixture.verifier.verify(request()).await.is_err());
            let calls = fixture.calls();
            assert!(calls.contains("awskms://active"));
            assert!(calls.contains("awskms://retiring"));
            assert!(!calls.contains("verify-attestation"));
        }

        #[tokio::test]
        async fn single_deadline_covers_every_command_and_operational_failure_does_not_fallback() {
            let fixture = Fixture::new(policy(), Duration::from_millis(750), "sleep 0.4");
            assert!(fixture.verifier.verify(request()).await.is_err());
            assert!(fixture.calls().contains("verify-attestation"));
            let fixture = Fixture::new(
                rotating_policy(wall_time().unwrap().as_secs() + 60),
                Duration::from_secs(5),
                "head -c 1048577 /dev/zero; exit 0",
            );
            assert!(fixture.verifier.verify(request()).await.is_err());
            assert_eq!(fixture.calls().lines().count(), 1);
        }

        #[tokio::test]
        async fn invalid_request_and_mutated_program_never_launch() {
            let fixture = Fixture::new(policy(), Duration::from_secs(5), "");
            let mut invalid = request();
            invalid.reference.registry = "--help".into();
            assert!(matches!(
                fixture.verifier.verify(invalid).await,
                Err(rustok_modules::TrustVerificationError::InvalidRequest(_))
            ));
            fs::write(&fixture.program, b"#!/bin/sh\nexit 0\n").unwrap();
            assert!(matches!(
                fixture.verifier.verify(request()).await,
                Err(rustok_modules::TrustVerificationError::Unavailable(_))
            ));
            assert!(fixture.calls().is_empty());
        }
    }

    #[test]
    fn verifier_requires_current_slsa_and_cyclonedx_predicate_types() {
        assert_eq!(
            REQUIRED_ATTESTATION_TYPES,
            [
                "https://slsa.dev/provenance/v1",
                "https://cyclonedx.org/bom",
            ]
        );
    }

    #[test]
    fn attestation_subject_uses_the_digest_pinned_oci_manifest() {
        let reference = OciArtifactReference {
            registry: "registry.example".to_string(),
            repository: "modules/example".to_string(),
            digest: format!("sha256:{DIGEST}"),
        };

        assert_eq!(
            expected_manifest_sha256(&reference).expect("valid manifest subject"),
            DIGEST
        );
    }

    #[test]
    fn verified_outputs_have_distinct_typed_evidence_identities() {
        let subject = format!("registry.example/module@sha256:{DIGEST}");
        let signature = verified_evidence_reference(
            &subject,
            TrustEvidenceKind::Signature,
            "cosign-signature",
            b"signature",
        );
        let provenance = verified_evidence_reference(
            &subject,
            TrustEvidenceKind::Provenance,
            "slsa-provenance",
            b"provenance",
        );
        let sbom = verified_evidence_reference(
            &subject,
            TrustEvidenceKind::Sbom,
            "cyclonedx-sbom",
            b"sbom",
        );

        assert_ne!(signature.digest, provenance.digest);
        assert_ne!(signature.digest, sbom.digest);
        assert_ne!(provenance.digest, sbom.digest);
        assert!(signature.validate());
        assert!(provenance.validate());
        assert!(sbom.validate());
    }

    fn policy() -> VerificationPolicy {
        VerificationPolicy {
            repositories: vec![crate::TrustRepository {
                registry: "registry.example".into(),
                repository: "modules/sample".into(),
            }],
            trust_policy_revision: 1,
            capability_policy_revision: 1,
            trust_root: VerificationTrustRoots {
                active: VerificationTrustRoot::KeylessSigstore {
                    allowed_signer_identities: vec!["builder@rustok.dev".into()],
                    allowed_oidc_issuers: vec!["https://issuer.rustok.dev".into()],
                    require_transparency_bundle: true,
                },
                retiring: None,
            },
            allowed_builders: vec!["https://build.rustok.dev/worker".into()],
            allowed_source_repositories: vec!["https://github.com/rustok/module".into()],
            allowed_source_refs: vec!["refs/heads/main".into()],
            allowed_build_types: vec!["https://rustok.dev/build/wasm/v1".into()],
            allowed_licenses: vec!["MIT".into(), "Apache-2.0".into()],
            allowed_cyclonedx_spec_versions: vec!["1.6".into()],
            maximum_vulnerability_severity: "medium".into(),
        }
    }

    fn cosign_output(statement: &str) -> Vec<u8> {
        serde_json::to_vec(&json!([{ "payload": STANDARD.encode(statement) }]))
            .expect("fixture output")
    }

    fn statement(source: &str) -> serde_json::Value {
        serde_json::from_str(source).expect("statement fixture")
    }

    fn cosign_output_value(statement: &serde_json::Value) -> Vec<u8> {
        cosign_output(&serde_json::to_string(statement).expect("statement JSON"))
    }

    #[test]
    fn tagged_cosign_legacy_envelope_preserves_v1_predicate_and_policy_checks() {
        let mut slsa = statement(include_str!("../fixtures/slsa-statement.json"));
        slsa["_type"] = json!("https://in-toto.io/Statement/v0.1");
        assert!(
            validate_slsa_with_alloy(&cosign_output_value(&slsa), DIGEST, &policy(), None).is_ok()
        );
        let mut old_predicate = slsa.clone();
        old_predicate["predicateType"] = json!("https://slsa.dev/provenance/v0.2");
        assert!(
            validate_slsa_with_alloy(
                &cosign_output_value(&old_predicate),
                DIGEST,
                &policy(),
                None
            )
            .is_err()
        );
        let mut wrong_builder = slsa.clone();
        wrong_builder["predicate"]["runDetails"]["builder"]["id"] =
            json!("https://unapproved.example");
        assert!(
            validate_slsa_with_alloy(
                &cosign_output_value(&wrong_builder),
                DIGEST,
                &policy(),
                None
            )
            .is_err()
        );
        slsa["_type"] = json!("https://in-toto.io/Statement/v0.2");
        assert!(
            validate_slsa_with_alloy(&cosign_output_value(&slsa), DIGEST, &policy(), None).is_err()
        );

        let mut bom = statement(include_str!("../fixtures/cyclonedx-statement.json"));
        bom["_type"] = json!("https://in-toto.io/Statement/v0.1");
        assert!(validate_cyclonedx(&cosign_output_value(&bom), DIGEST, &policy()).is_ok());
        let mut denied_license = policy();
        denied_license.allowed_licenses = vec!["MIT".into()];
        assert!(validate_cyclonedx(&cosign_output_value(&bom), DIGEST, &denied_license).is_err());
        bom["_type"] = json!("unrecognized");
        assert!(validate_cyclonedx(&cosign_output_value(&bom), DIGEST, &policy()).is_err());
    }

    #[test]
    fn slsa_fixture_requires_exact_subject_digest() {
        let output = cosign_output(include_str!("../fixtures/slsa-statement.json"));
        assert!(validate_slsa_with_alloy(&output, DIGEST, &policy(), None).is_ok());
        assert!(
            validate_slsa_with_alloy(
                &output,
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                &policy(),
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn slsa_fixture_requires_exact_builder_build_type_source_and_ref() {
        let fixture = statement(include_str!("../fixtures/slsa-statement.json"));
        for (pointer, replacement) in [
            (
                "/predicate/runDetails/builder/id",
                "https://attacker.invalid/worker",
            ),
            (
                "/predicate/buildDefinition/buildType",
                "https://attacker.invalid/build",
            ),
            (
                "/predicate/buildDefinition/externalParameters/source/uri",
                "https://attacker.invalid/module",
            ),
            (
                "/predicate/buildDefinition/externalParameters/source/ref",
                "refs/heads/unreviewed",
            ),
        ] {
            let mut substituted = fixture.clone();
            *substituted
                .pointer_mut(pointer)
                .expect("fixture policy field") = json!(replacement);
            assert!(
                validate_slsa_with_alloy(
                    &cosign_output_value(&substituted),
                    DIGEST,
                    &policy(),
                    None,
                )
                .is_err(),
                "substituted SLSA field {pointer} must fail closed"
            );
        }
    }

    #[test]
    fn alloy_workspace_slsa_requires_the_exact_owner_receipt_binding() {
        let tenant_id =
            Uuid::parse_str("11111111-1111-1111-1111-111111111111").expect("tenant UUID");
        let script_id =
            Uuid::parse_str("22222222-2222-2222-2222-222222222222").expect("script UUID");
        let binding = TrustAlloyWorkspaceProvenance {
            request_id: "request-1".to_string(),
            alloy_tenant_id: tenant_id,
            alloy_script_id: script_id,
            source_revision: 7,
            source_digest: format!("sha256:{DIGEST}"),
            review_digest: format!("sha256:{}", "b".repeat(64)),
            descriptor_digest: format!("sha256:{}", "c".repeat(64)),
            workspace_entrypoint: "src/main.rhai".to_string(),
        };
        let mut alloy_policy = policy();
        alloy_policy.allowed_builders = vec![ALLOY_WORKSPACE_PUBLICATION_BUILDER_ID.to_string()];
        alloy_policy.allowed_build_types = vec![ALLOY_WORKSPACE_PUBLICATION_BUILD_TYPE.to_string()];
        alloy_policy.allowed_source_repositories =
            vec![ALLOY_WORKSPACE_PUBLICATION_SOURCE_URI.to_string()];
        alloy_policy.allowed_source_refs = vec![ALLOY_WORKSPACE_PUBLICATION_SOURCE_REF.to_string()];
        let mut statement = statement(include_str!("../fixtures/slsa-statement.json"));
        *statement
            .pointer_mut("/predicate/runDetails/builder/id")
            .expect("builder") = json!(ALLOY_WORKSPACE_PUBLICATION_BUILDER_ID);
        *statement
            .pointer_mut("/predicate/buildDefinition/buildType")
            .expect("build type") = json!(ALLOY_WORKSPACE_PUBLICATION_BUILD_TYPE);
        *statement
            .pointer_mut("/predicate/buildDefinition/externalParameters/source/uri")
            .expect("source URI") = json!(ALLOY_WORKSPACE_PUBLICATION_SOURCE_URI);
        *statement
            .pointer_mut("/predicate/buildDefinition/externalParameters/source/ref")
            .expect("source ref") = json!(ALLOY_WORKSPACE_PUBLICATION_SOURCE_REF);
        statement["predicate"]["buildDefinition"]["externalParameters"]["rustok"] = json!({
            "artifactOrigin": "alloy_authored",
            "requestId": binding.request_id.as_str(),
            "alloyTenantId": binding.alloy_tenant_id,
            "alloyScriptId": binding.alloy_script_id,
            "sourceRevision": binding.source_revision,
            "sourceDigest": binding.source_digest.as_str(),
            "reviewDigest": binding.review_digest.as_str(),
            "descriptorDigest": binding.descriptor_digest.as_str(),
            "workspaceEntrypoint": binding.workspace_entrypoint.as_str(),
        });
        let output = cosign_output_value(&statement);
        assert!(validate_slsa_with_alloy(&output, DIGEST, &alloy_policy, Some(&binding)).is_ok());

        statement["predicate"]["buildDefinition"]["externalParameters"]["rustok"]["sourceRevision"] =
            json!(8);
        assert!(
            validate_slsa_with_alloy(
                &cosign_output_value(&statement),
                DIGEST,
                &alloy_policy,
                Some(&binding),
            )
            .is_err()
        );
    }

    #[test]
    fn cyclonedx_fixture_enforces_license_and_vulnerability_policy() {
        let output = cosign_output(include_str!("../fixtures/cyclonedx-statement.json"));
        assert!(validate_cyclonedx(&output, DIGEST, &policy()).is_ok());

        let mut denied_license = policy();
        denied_license.allowed_licenses = vec!["MIT".into()];
        assert!(validate_cyclonedx(&output, DIGEST, &denied_license).is_err());

        let mut denied_severity = policy();
        denied_severity.maximum_vulnerability_severity = "low".into();
        assert!(validate_cyclonedx(&output, DIGEST, &denied_severity).is_err());
    }

    #[test]
    fn cyclonedx_nested_and_malformed_policy_inputs_fail_closed() {
        let valid = statement(include_str!("../fixtures/cyclonedx-statement.json"));
        let mut nested = valid.clone();
        nested["predicate"]["components"][0]["components"] = json!([
            {"name":"nested","licenses":[{"license":{"id":"MIT"}}]}
        ]);
        assert!(validate_cyclonedx(&cosign_output_value(&nested), DIGEST, &policy()).is_ok());
        nested["predicate"]["components"][0]["components"][0]["licenses"][0]["license"]["id"] =
            json!("GPL-3.0");
        assert!(validate_cyclonedx(&cosign_output_value(&nested), DIGEST, &policy()).is_err());
        for field in ["components", "vulnerabilities", "metadata"] {
            let mut malformed = valid.clone();
            malformed["predicate"][field] = json!({});
            if field == "metadata" {
                malformed["predicate"][field] = json!("invalid");
            }
            assert!(
                validate_cyclonedx(&cosign_output_value(&malformed), DIGEST, &policy()).is_err(),
                "{field}"
            );
        }
        let mut nested = valid.clone();
        nested["predicate"]["components"][0]["components"] = json!({"hidden":"invalid"});
        assert!(validate_cyclonedx(&cosign_output_value(&nested), DIGEST, &policy()).is_err());

        let mut wrong_statement = valid;
        wrong_statement["_type"] = json!("other");
        assert!(
            validate_cyclonedx(&cosign_output_value(&wrong_statement), DIGEST, &policy()).is_err()
        );
        let mut slsa = statement(include_str!("../fixtures/slsa-statement.json"));
        slsa["_type"] = json!("other");
        assert!(
            validate_slsa_with_alloy(&cosign_output_value(&slsa), DIGEST, &policy(), None).is_err()
        );
    }

    #[test]
    fn cyclonedx_fixture_requires_subject_schema_component_licenses_and_ratings() {
        let fixture = statement(include_str!("../fixtures/cyclonedx-statement.json"));
        let cases = [
            "/subject/0/digest/sha256",
            "/predicate/specVersion",
            "/predicate/metadata/component/licenses",
            "/predicate/components/0/licenses",
            "/predicate/vulnerabilities/0/ratings",
        ];
        for pointer in cases {
            let mut invalid = fixture.clone();
            *invalid.pointer_mut(pointer).expect("fixture policy field") = match pointer {
                "/subject/0/digest/sha256" => json!("b".repeat(64)),
                "/predicate/specVersion" => json!("0.1"),
                _ => json!([]),
            };
            assert!(
                validate_cyclonedx(&cosign_output_value(&invalid), DIGEST, &policy()).is_err(),
                "invalid CycloneDX field {pointer} must fail closed"
            );
        }
    }

    #[test]
    fn cyclonedx_fixture_rejects_unknown_or_over_policy_severity() {
        let fixture = statement(include_str!("../fixtures/cyclonedx-statement.json"));
        for severity in ["unknown", "high", "critical"] {
            let mut invalid = fixture.clone();
            *invalid
                .pointer_mut("/predicate/vulnerabilities/0/ratings/0/severity")
                .expect("fixture severity") = json!(severity);
            assert!(
                validate_cyclonedx(&cosign_output_value(&invalid), DIGEST, &policy()).is_err(),
                "severity {severity} must fail medium policy"
            );
        }
    }

    #[test]
    fn cosign_envelope_rejects_missing_malformed_or_empty_attestations() {
        assert!(attestation_statements(br#"[{"payload":"%%%"}]"#).is_err());
        assert!(attestation_statements(br#"[{"not_payload":"value"}]"#).is_err());
        assert!(attestation_statements(b"[]").is_err());
    }
}
