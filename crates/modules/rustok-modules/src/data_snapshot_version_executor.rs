//! Offline AWS restore version executor; only the owner broker may dispatch.
//! The deployment must protect all pinned files, their parent directories,
//! interpreter/CLI dependencies and temporary session credentials.
use crate::{
    ArtifactDataError, ArtifactDataRestoreCancelRequest, ArtifactDataRestoreCleanupEvidence,
    ArtifactDataRestoreVersionAttempt, ArtifactDataRestoreVersionIdentity,
};
use chrono::{DateTime, Utc};
use rustok_secrets::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncReadExt;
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
    ArtifactDataError::Storage(
        "AWS restore version executor outcome unconfirmed; retain admission".into(),
    )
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
}

/// Reviewed input only. No pre-issued cleanup credentials enter the executor.
pub struct AwsRestoreVersionExecutor {
    installation: AwsRestoreVersionInstallation,
    executor_id: Uuid,
    plan: Vec<u8>,
}

/// Host issuer return, bound to one committed attempt. Never serialized or
/// returned to a tenant/operator. Only the trusted host can construct it.
/// Structural validation is not independent AWS issuer/permission evidence.
pub struct AwsRestoreVersionCredential {
    attempt_id: Uuid,
    access_key_id: SecretString,
    secret_access_key: SecretString,
    session_token: SecretString,
    expires_at: DateTime<Utc>,
}

impl AwsRestoreVersionCredential {
    pub fn new(
        attempt_id: Uuid,
        access_key_id: SecretString,
        secret_access_key: SecretString,
        session_token: SecretString,
        expires_at: DateTime<Utc>,
    ) -> Result<Self, ArtifactDataError> {
        if attempt_id.is_nil()
            || !access_key_id.expose_secret().starts_with("ASIA")
            || [&access_key_id, &secret_access_key, &session_token]
                .iter()
                .any(|secret| {
                    secret.expose_secret().is_empty()
                        || secret
                            .expose_secret()
                            .chars()
                            .any(|c| c.is_whitespace() || c.is_control())
                })
            || expires_at <= Utc::now()
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        Ok(Self {
            attempt_id,
            access_key_id,
            secret_access_key,
            session_token,
            expires_at,
        })
    }

    fn verify_for(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
    ) -> Result<(), ArtifactDataError> {
        if self.attempt_id != attempt.attempt_id || self.expires_at <= Utc::now() {
            return Err(uncertain());
        }
        Ok(())
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("AWS_CONFIG_FILE", "/dev/null")
            .env("AWS_SHARED_CREDENTIALS_FILE", "/dev/null")
            .env("AWS_ACCESS_KEY_ID", self.access_key_id.expose_secret())
            .env(
                "AWS_SECRET_ACCESS_KEY",
                self.secret_access_key.expose_secret(),
            )
            .env("AWS_SESSION_TOKEN", self.session_token.expose_secret())
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("AWS_MAX_ATTEMPTS", "1")
            .env("AWS_RETRY_MODE", "standard")
            .env("AWS_PAGER", "")
            .env("AWS_CLI_AUTO_PROMPT", "off");
        command
    }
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
    ) -> Result<Self, ArtifactDataError> {
        if !cfg!(target_os = "linux")
            || executor_id.is_nil()
            || plan.is_empty()
            || plan.len() > MAX_PLAN
            || ![
                &installation.python,
                &installation.aws,
                &installation.scripts_dir,
            ]
            .iter()
            .all(|path| path.is_absolute())
            || ![&installation.python_digest, &installation.aws_digest]
                .into_iter()
                .chain(installation.script_digests.iter())
                .all(|digest| crate::installation::valid_digest(digest))
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        Ok(Self {
            installation,
            executor_id,
            plan,
        })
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
        let metadata = tokio::fs::symlink_metadata(&i.scripts_dir)
            .await
            .map_err(|_| uncertain())?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(uncertain());
        }
        Ok(())
    }

    pub(crate) async fn execute_once(
        self,
        identity: ArtifactDataRestoreVersionIdentity,
        credential: AwsRestoreVersionCredential,
    ) -> Result<AwsRestoreVersionExecution, ArtifactDataError> {
        self.verify_installation().await?;
        if identity.attempt.executor_id != self.executor_id
            || crate::installation::sha256_digest(&self.plan) != identity.attempt.plan_digest
        {
            return Err(uncertain());
        }
        credential.verify_for(&identity.attempt)?;
        let output = tokio::time::timeout(TIMEOUT, self.run(&identity.attempt, &credential))
            .await
            .map_err(|_| uncertain())??;
        Ok(AwsRestoreVersionExecution {
            identity,
            observation_digest: crate::installation::sha256_digest(&output),
            observation: output,
        })
    }

    // The Python tool is read-only. Exactly one provider mutation lives here,
    // after owner admission and an unchanged complete reviewed inventory.
    async fn run(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
        credential: &AwsRestoreVersionCredential,
    ) -> Result<Vec<u8>, ArtifactDataError> {
        let before = self.inspect(attempt, credential, 2).await?;
        verify_report(&self.plan, attempt, &before, "unchanged")?;
        self.verify_installation().await?;
        credential.verify_for(attempt)?;
        let mut command = credential.command(&self.installation.aws);
        command
            .args([
                "--no-cli-pager",
                "--no-cli-auto-prompt",
                "--output",
                "json",
                "--region",
                &attempt.region,
                "--endpoint-url",
            ])
            .arg(format!("https://s3.{}.amazonaws.com", attempt.region))
            .args([
                "s3api",
                "delete-object",
                "--bucket",
                &attempt.bucket,
                "--expected-bucket-owner",
                &attempt.bucket_owner,
            ])
            .arg(format!("--key={}", attempt.storage_key))
            .arg(format!("--version-id={}", attempt.version_id));
        let acknowledgement = run_command(command, None, 0).await?;
        verify_delete_acknowledgement(attempt, &acknowledgement)?;
        credential.verify_for(attempt)?;
        let after = self.inspect(attempt, credential, 0).await?;
        verify_report(&self.plan, attempt, &after, "selected_version_absent")?;
        Ok(after)
    }

    async fn inspect(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
        credential: &AwsRestoreVersionCredential,
        exit_code: i32,
    ) -> Result<Vec<u8>, ArtifactDataError> {
        let i = &self.installation;
        let digest = attempt
            .plan_digest
            .strip_prefix("sha256:")
            .ok_or_else(uncertain)?;
        let mut command = credential.command(&i.python);
        command
            .args(["-I", "-B"])
            .arg(i.scripts_dir.join(SCRIPTS[0]))
            .arg("--aws-executable")
            .arg(&i.aws)
            .args(["inspect", "--plan", "-", "--confirm-plan-sha256", digest]);
        run_command(command, Some(&self.plan), exit_code).await
    }
}

async fn run_command(
    command: Command,
    plan: Option<&[u8]>,
    exit_code: i32,
) -> Result<Vec<u8>, ArtifactDataError> {
    crate::storage_process::run(command, plan, MAX_OBSERVATION, exit_code)
        .await
        .map_err(|_| uncertain())
}

fn verify_delete_acknowledgement(
    attempt: &ArtifactDataRestoreVersionAttempt,
    raw: &[u8],
) -> Result<(), ArtifactDataError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Acknowledgement {
        version_id: String,
        #[serde(default)]
        delete_marker: bool,
    }
    let response: Acknowledgement = serde_json::from_slice(raw).map_err(|_| uncertain())?;
    if response.version_id != attempt.version_id || response.delete_marker != attempt.delete_marker
    {
        return Err(uncertain());
    }
    Ok(())
}

async fn verify_file(path: &Path, digest: &str) -> Result<(), ArtifactDataError> {
    let metadata = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|_| uncertain())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(uncertain());
    }
    let mut file = tokio::fs::File::open(path).await.map_err(|_| uncertain())?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).await.map_err(|_| uncertain())?;
        if count == 0 {
            break;
        }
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
    if attempt.delete_marker {
        "delete_marker"
    } else {
        "version"
    }
}

fn verify_plan(
    raw: &[u8],
    executor_id: Uuid,
    request: &ArtifactDataRestoreCancelRequest,
    evidence: &ArtifactDataRestoreCleanupEvidence,
    attempt: &ArtifactDataRestoreVersionAttempt,
) -> Result<(), ArtifactDataError> {
    let invalid = || ArtifactDataError::RestorePrecondition;
    if raw.is_empty()
        || raw.len() > MAX_PLAN
        || executor_id != attempt.executor_id
        || crate::installation::sha256_digest(raw) != attempt.plan_digest
    {
        return Err(invalid());
    }
    let plan: Value = serde_json::from_slice(raw).map_err(|_| invalid())?;
    let selection = &plan["selection"];
    let scope = &request.restore.target;
    if plan["schema"] != "rustok-aws-s3-restore-version-delete-v1"
        || plan["key"] != attempt.storage_key
        || plan["version_id"] != attempt.version_id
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
        || !selection["target_keys"].as_array().is_some_and(|keys| {
            keys.iter()
                .any(|key| key.as_str() == Some(attempt.storage_key.as_str()))
        })
    {
        return Err(invalid());
    }
    // The pinned Python parser rejects duplicate keys and performs full
    // inventory/protection/shape checks before the owner issues a mutation.
    Ok(())
}

fn verify_selection_keys(raw_plan: &[u8], keys: &[String]) -> Result<(), ArtifactDataError> {
    let plan: Value =
        serde_json::from_slice(raw_plan).map_err(|_| ArtifactDataError::RestorePrecondition)?;
    let mut selected: Vec<String> =
        serde_json::from_value(plan["selection"]["target_keys"].clone())
            .map_err(|_| ArtifactDataError::RestorePrecondition)?;
    let mut expected = keys.to_vec();
    selected.sort_unstable();
    expected.sort_unstable();
    if selected != expected {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

fn verify_report(
    raw_plan: &[u8],
    attempt: &ArtifactDataRestoreVersionAttempt,
    raw: &[u8],
    expected_status: &str,
) -> Result<(), ArtifactDataError> {
    let plan: Value = serde_json::from_slice(raw_plan).map_err(|_| uncertain())?;
    let report: Value = serde_json::from_slice(raw).map_err(|_| uncertain())?;
    if report["schema"] != "rustok-aws-s3-restore-version-observation-v1"
        || report["target"] != target(attempt)
        || report["selection_sha256"] != plan["selection_sha256"]
        || report["key"] != attempt.storage_key
        || report["version_id"] != attempt.version_id
        || report["kind"] != kind(attempt)
        || report["status"] != expected_status
        || (expected_status == "unchanged" && report["state"] != plan["before"])
        || report["physical_reclamation_proven"] != false
        || report["external_quiescence_proven"] != false
        || report["finalization_authority"] != false
        || !report["state"].is_object()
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
            attempt_id: Uuid::new_v4(),
            executor_id: Uuid::new_v4(),
            bucket_owner: "123456789012".into(),
            bucket: "fixture-bucket".into(),
            region: "eu-west-1".into(),
            storage_key: "fixture/key".into(),
            version_id: "exact-version".into(),
            delete_marker: false,
            plan_digest: format!("sha256:{}", "a".repeat(64)),
            fence_digest: format!("sha256:{}", "b".repeat(64)),
            deployment_digest: format!("sha256:{}", "c".repeat(64)),
        }
    }

    #[test]
    fn selection_must_equal_full_owner_inventory() {
        let keys = vec!["a".to_owned(), "b".to_owned()];
        for (selection, accepted) in [
            (json!(["b", "a"]), true),
            (json!(["a"]), false),
            (json!(["a", "b", "b"]), false),
            (json!(["a", "other"]), false),
        ] {
            let plan = serde_json::to_vec(&json!({"selection":{"target_keys":selection}})).unwrap();
            assert_eq!(verify_selection_keys(&plan, &keys).is_ok(), accepted);
        }
    }

    #[test]
    fn acknowledgement_requires_exact_version_and_marker() {
        let mut attempt = attempt();
        assert!(
            verify_delete_acknowledgement(&attempt, br#"{"VersionId":"exact-version"}"#).is_ok()
        );
        for raw in [
            br#"{"VersionId":"other"}"#.as_slice(),
            br#"{"VersionId":"exact-version","DeleteMarker":true}"#.as_slice(),
            br#"{"VersionId":"exact-version","VersionId":"other"}"#.as_slice(),
            br#"{"VersionId":"exact-version","DeleteMarker":null}"#.as_slice(),
        ] {
            assert!(verify_delete_acknowledgement(&attempt, raw).is_err());
        }
        attempt.delete_marker = true;
        assert!(
            verify_delete_acknowledgement(
                &attempt,
                br#"{"VersionId":"exact-version","DeleteMarker":true}"#
            )
            .is_ok()
        );
        assert!(
            verify_delete_acknowledgement(&attempt, br#"{"VersionId":"exact-version"}"#).is_err()
        );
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
        assert!(
            verify_report(
                &plan,
                &attempt,
                &serde_json::to_vec(&report).unwrap(),
                "selected_version_absent"
            )
            .is_ok()
        );
        for (field, value) in [
            ("version_id", json!("other")),
            ("kind", json!("delete_marker")),
            ("status", json!("unchanged")),
            ("finalization_authority", json!(true)),
        ] {
            let previous = report[field].clone();
            report[field] = value;
            assert!(
                verify_report(
                    &plan,
                    &attempt,
                    &serde_json::to_vec(&report).unwrap(),
                    "selected_version_absent"
                )
                .is_err()
            );
            report[field] = previous;
        }
    }
}
