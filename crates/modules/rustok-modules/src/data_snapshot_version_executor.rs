//! Offline AWS restore version executor; only the owner broker may dispatch.
//! The deployment must protect all pinned files, their parent directories,
//! interpreter/CLI dependencies, journal root and temporary session credentials.
use crate::{
    ArtifactDataError, ArtifactDataRestoreCancelRequest, ArtifactDataRestoreCleanupEvidence,
    ArtifactDataRestoreVersionAttempt, ArtifactDataRestoreVersionIdentity,
};
use rustok_secrets::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::{Path, PathBuf}, process::Stdio, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, process::Command};
use uuid::Uuid;

const MAX_PLAN: usize = 4 * 1024 * 1024;
const MAX_OBSERVATION: usize = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(600);
const SCRIPTS: [&str; 4] = [
    "aws-s3-restore-version-maintenance.py",
    "aws-s3-restore-cleanup-inspect.py",
    "aws-s3-multipart-maintenance.py",
    "aws-s3-cas-credential-fence.py",
];

fn uncertain() -> ArtifactDataError {
    ArtifactDataError::Storage("AWS restore version executor outcome unconfirmed; retain admission".into())
}

/// Host-pinned installation, not a proof of immutability or provider identity.
/// Digests use the exact file bytes (sha256: prefix). Script hashes are in
/// version, inspection, multipart, CAS fence order.
pub struct AwsRestoreVersionInstallation {
    pub python: PathBuf,
    pub python_digest: String,
    pub aws: PathBuf,
    pub aws_digest: String,
    pub scripts_dir: PathBuf,
    pub script_digests: [String; 4],
    pub journal_dir: PathBuf,
}

/// One reviewed plan and explicit temporary session. No Clone, Debug or
/// serialization. The broker consumes this value before any provider dispatch.
pub struct AwsRestoreVersionExecutor {
    installation: AwsRestoreVersionInstallation,
    executor_id: Uuid,
    plan: Vec<u8>,
    access_key_id: SecretString,
    secret_access_key: SecretString,
    session_token: SecretString,
}

/// Local return only. Retain these exact bytes for independent verification.
/// Neither the returned digest nor this type settles the database admission.
pub struct AwsRestoreVersionExecution {
    pub identity: ArtifactDataRestoreVersionIdentity,
    pub observation: Vec<u8>,
    pub observation_digest: String,
}

impl AwsRestoreVersionExecutor {
    pub fn new(
        installation: AwsRestoreVersionInstallation,
        executor_id: Uuid,
        plan: Vec<u8>,
        access_key_id: SecretString,
        secret_access_key: SecretString,
        session_token: SecretString,
    ) -> Result<Self, ArtifactDataError> {
        if !cfg!(unix) || executor_id.is_nil() || plan.is_empty() || plan.len() > MAX_PLAN
            || ![&installation.python, &installation.aws, &installation.scripts_dir,
                &installation.journal_dir].iter().all(|path| path.is_absolute())
            || ![&installation.python_digest, &installation.aws_digest].into_iter()
                .chain(installation.script_digests.iter())
                .all(|digest| crate::installation::valid_digest(digest))
            || [&access_key_id, &secret_access_key, &session_token].iter()
                .any(|secret| secret.expose_secret().trim().is_empty())
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        Ok(Self { installation, executor_id, plan, access_key_id, secret_access_key, session_token })
    }

    pub(crate) fn verify_request(
        &self,
        request: &ArtifactDataRestoreCancelRequest,
        evidence: &ArtifactDataRestoreCleanupEvidence,
        attempt: &ArtifactDataRestoreVersionAttempt,
    ) -> Result<(), ArtifactDataError> {
        verify_plan(&self.plan, self.executor_id, request, evidence, attempt)
    }

    pub(crate) fn installation(&self) -> &AwsRestoreVersionInstallation {
        &self.installation
    }

    pub(crate) fn raw_plan(&self) -> &[u8] {
        &self.plan
    }

    pub(crate) fn verify_keys(&self, keys: &[String]) -> Result<(), ArtifactDataError> {
        verify_selection_keys(&self.plan, keys)
    }

    pub(crate) async fn verify_installation(&self) -> Result<(), ArtifactDataError> {
        let i = &self.installation;
        verify_file(&i.python, &i.python_digest).await?;
        verify_file(&i.aws, &i.aws_digest).await?;
        for (name, digest) in SCRIPTS.iter().zip(&i.script_digests) {
            verify_file(&i.scripts_dir.join(name), digest).await?;
        }
        for directory in [&i.scripts_dir, &i.journal_dir] {
            let metadata = tokio::fs::symlink_metadata(directory).await.map_err(|_| uncertain())?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(uncertain());
            }
        }
        Ok(())
    }

    pub(crate) async fn execute_once(
        self,
        identity: ArtifactDataRestoreVersionIdentity,
    ) -> Result<AwsRestoreVersionExecution, ArtifactDataError> {
        // Recheck the same files after admission. A failure consumes the
        // attempt; a paused process or child may still require external fencing.
        self.verify_installation().await?;
        if identity.attempt.executor_id != self.executor_id
            || crate::installation::sha256_digest(&self.plan) != identity.attempt.plan_digest
        {
            return Err(uncertain());
        }
        let output = tokio::time::timeout(TIMEOUT, self.run(&identity.attempt))
            .await.map_err(|_| uncertain())??;
        verify_observation(&self.plan, &identity.attempt, &output)?;
        Ok(AwsRestoreVersionExecution {
            identity, observation_digest: crate::installation::sha256_digest(&output),
            observation: output,
        })
    }

    async fn run(&self, attempt: &ArtifactDataRestoreVersionAttempt) -> Result<Vec<u8>, ArtifactDataError> {
        let i = &self.installation;
        let digest = attempt.plan_digest.strip_prefix("sha256:").ok_or_else(uncertain)?;
        let mut child = Command::new(&i.python)
            .env_clear()
            .env("AWS_CONFIG_FILE", "/dev/null")
            .env("AWS_SHARED_CREDENTIALS_FILE", "/dev/null")
            .env("AWS_ACCESS_KEY_ID", self.access_key_id.expose_secret())
            .env("AWS_SECRET_ACCESS_KEY", self.secret_access_key.expose_secret())
            .env("AWS_SESSION_TOKEN", self.session_token.expose_secret())
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("AWS_MAX_ATTEMPTS", "1")
            .env("AWS_RETRY_MODE", "standard")
            .env("AWS_PAGER", "")
            .env("AWS_CLI_AUTO_PROMPT", "off")
            .args(["-I", "-B"])
            .arg(i.scripts_dir.join(SCRIPTS[0]))
            .arg("--aws-executable").arg(&i.aws)
            .args(["apply", "--plan", "-", "--confirm-plan-sha256", digest, "--journal-dir"])
            .arg(&i.journal_dir)
            .args(["--exclusive-drain", "--owner-approved-abandonment", "--retention-reviewed"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn().map_err(|_| uncertain())?;
        let mut input = child.stdin.take().ok_or_else(uncertain)?;
        let stdout = child.stdout.take().ok_or_else(uncertain)?;
        let mut output = Vec::new();
        // Read concurrently with writing the bounded plan; no pipe deadlock.
        tokio::try_join!(
            async { input.write_all(&self.plan).await?; input.shutdown().await },
            async { stdout.take((MAX_OBSERVATION + 1) as u64).read_to_end(&mut output).await.map(|_| ()) },
        ).map_err(|_| uncertain())?;
        drop(input);
        if output.len() > MAX_OBSERVATION || !child.wait().await.map_err(|_| uncertain())?.success() {
            return Err(uncertain());
        }
        Ok(output)
    }
}

async fn verify_file(path: &Path, digest: &str) -> Result<(), ArtifactDataError> {
    let metadata = tokio::fs::symlink_metadata(path).await.map_err(|_| uncertain())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(uncertain());
    }
    let mut file = tokio::fs::File::open(path).await.map_err(|_| uncertain())?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).await.map_err(|_| uncertain())?;
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    if format!("sha256:{}", hex::encode(hash.finalize())) != digest {
        return Err(uncertain());
    }
    Ok(())
}

fn target(attempt: &ArtifactDataRestoreVersionAttempt) -> Value {
    json!({"bucket": attempt.bucket, "owner": attempt.bucket_owner, "region": attempt.region})
}

fn kind(attempt: &ArtifactDataRestoreVersionAttempt) -> &'static str {
    if attempt.delete_marker { "delete_marker" } else { "version" }
}

fn verify_plan(
    raw: &[u8],
    executor_id: Uuid,
    request: &ArtifactDataRestoreCancelRequest,
    evidence: &ArtifactDataRestoreCleanupEvidence,
    attempt: &ArtifactDataRestoreVersionAttempt,
) -> Result<(), ArtifactDataError> {
    let invalid = || ArtifactDataError::RestorePrecondition;
    if raw.is_empty() || raw.len() > MAX_PLAN || executor_id != attempt.executor_id
        || crate::installation::sha256_digest(raw) != attempt.plan_digest
    {
        return Err(invalid());
    }
    let plan: Value = serde_json::from_slice(raw).map_err(|_| invalid())?;
    let selection = &plan["selection"];
    let scope = &request.restore.target;
    if plan["schema"] != "rustok-aws-s3-restore-version-delete-v1"
        || plan["key"] != attempt.storage_key || plan["version_id"] != attempt.version_id
        || plan["kind"] != kind(attempt)
        || selection["schema"] != "rustok-aws-s3-restore-cleanup-selection-v1"
        || selection["target"] != target(attempt)
        || selection["tenant_id"] != scope.tenant_id.to_string()
        || selection["data_owner_id"] != scope.data_owner_id.to_string()
        || selection["namespace_instance_id"] != scope.namespace_instance_id.to_string()
        || selection["snapshot_id"] != request.restore.snapshot_id.to_string()
        || selection["restore_id"] != request.restore.context.idempotency_key.to_string()
        || selection["cancel_id"] != request.context.idempotency_key.to_string()
        || selection["evidence_id"] != evidence.evidence_id.to_string()
        || selection["evidence_digest"] != evidence.evidence_digest
        || selection["inventory_digest"] != evidence.inventory_digest
        || selection["deployment_digest"] != attempt.deployment_digest
        || !selection["target_keys"].as_array().is_some_and(|keys|
            keys.iter().any(|key| key.as_str() == Some(attempt.storage_key.as_str())))
    {
        return Err(invalid());
    }
    // The pinned Python parser rejects duplicate keys and performs full
    // inventory/protection/shape checks before issuing any provider mutation.
    Ok(())
}

fn verify_selection_keys(raw_plan: &[u8], keys: &[String]) -> Result<(), ArtifactDataError> {
    let plan: Value = serde_json::from_slice(raw_plan).map_err(|_| ArtifactDataError::RestorePrecondition)?;
    let mut selected: Vec<String> = serde_json::from_value(plan["selection"]["target_keys"].clone())
        .map_err(|_| ArtifactDataError::RestorePrecondition)?;
    let mut expected = keys.to_vec();
    selected.sort_unstable();
    expected.sort_unstable();
    if selected != expected {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

fn verify_observation(
    raw_plan: &[u8],
    attempt: &ArtifactDataRestoreVersionAttempt,
    raw: &[u8],
) -> Result<(), ArtifactDataError> {
    let plan: Value = serde_json::from_slice(raw_plan).map_err(|_| uncertain())?;
    let report: Value = serde_json::from_slice(raw).map_err(|_| uncertain())?;
    if report["schema"] != "rustok-aws-s3-restore-version-observation-v1"
        || report["target"] != target(attempt)
        || report["selection_sha256"] != plan["selection_sha256"]
        || report["key"] != attempt.storage_key || report["version_id"] != attempt.version_id
        || report["kind"] != kind(attempt) || report["status"] != "selected_version_absent"
        || report["physical_reclamation_proven"] != false
        || report["external_quiescence_proven"] != false
        || report["finalization_authority"] != false || !report["state"].is_object()
    {
        return Err(uncertain());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt() -> ArtifactDataRestoreVersionAttempt {
        ArtifactDataRestoreVersionAttempt {
            attempt_id: Uuid::new_v4(), executor_id: Uuid::new_v4(),
            bucket_owner: "123456789012".into(), bucket: "fixture-bucket".into(),
            region: "eu-west-1".into(), storage_key: "fixture/key".into(),
            version_id: "exact-version".into(), delete_marker: false,
            plan_digest: format!("sha256:{}", "a".repeat(64)),
            fence_digest: format!("sha256:{}", "b".repeat(64)),
            deployment_digest: format!("sha256:{}", "c".repeat(64)),
        }
    }

    #[test]
    fn selection_must_equal_full_owner_inventory() {
        let keys = vec!["a".to_owned(), "b".to_owned()];
        for (selection, accepted) in [
            (json!(["b","a"]), true),
            (json!(["a"]), false),
            (json!(["a","b","b"]), false),
            (json!(["a","other"]), false),
        ] {
            let plan = serde_json::to_vec(&json!({"selection":{"target_keys":selection}})).unwrap();
            assert_eq!(verify_selection_keys(&plan, &keys).is_ok(), accepted);
        }
    }

    #[test]
    fn observation_is_exact_and_never_finalization_authority() {
        let attempt = attempt();
        let plan = serde_json::to_vec(&json!({"selection_sha256": "reviewed"})).unwrap();
        let mut report = json!({
            "schema": "rustok-aws-s3-restore-version-observation-v1",
            "target": target(&attempt), "selection_sha256": "reviewed",
            "key": attempt.storage_key, "version_id": attempt.version_id, "kind": "version",
            "status": "selected_version_absent", "physical_reclamation_proven": false,
            "external_quiescence_proven": false, "finalization_authority": false, "state": {}
        });
        assert!(verify_observation(&plan, &attempt, &serde_json::to_vec(&report).unwrap()).is_ok());
        for (field, value) in [("version_id", json!("other")), ("kind", json!("delete_marker")),
            ("status", json!("unchanged")), ("finalization_authority", json!(true))] {
            let previous = report[field].clone();
            report[field] = value;
            assert!(verify_observation(&plan, &attempt, &serde_json::to_vec(&report).unwrap()).is_err());
            report[field] = previous;
        }
    }
}
