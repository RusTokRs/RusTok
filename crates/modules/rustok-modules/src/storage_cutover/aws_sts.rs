//! AWS-only offline generation credential adapter. No serving composition.
//! The operator must protect the executable and its supporting installation,
//! bootstrap credentials, and all IAM administration independently.
use super::{
    ArtifactStorageCutoverService, StorageCredentialIssuance, StorageCredentialProvider,
    StorageCredentialProviderError,
};
use crate::ModuleInstallationError;
use chrono::{DateTime, TimeDelta, Utc};
use rustok_secrets::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;
use std::{path::PathBuf, time::Duration};
use tokio::io::AsyncReadExt;

mod restore_version;
pub use restore_version::AwsStsRestoreVersionIssuer;

const SESSION_SECONDS: i64 = 900;
const MAX_RESPONSE: usize = 256 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
const IAM_ENDPOINT: &str = "https://iam.amazonaws.com";
const GENERATION_PREFIX: &str = "module-artifact/objects/platform/generations/";
const OBJECT_ACTIONS: &[&str] = &["s3:GetObject", "s3:PutObject", "s3:DeleteObject"];

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(values) => {
            let mut keys: Vec<_> = values.keys().collect();
            keys.sort_unstable();
            let parts = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        Value::String(key.clone()),
                        canonical_json(&values[key])
                    )
                })
                .collect::<Vec<_>>();
            format!("{{{}}}", parts.join(","))
        }
        _ => value.to_string(),
    }
}

pub(super) fn valid_role_id(id: &str) -> bool {
    id.starts_with("AROA")
        && (16..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

// One canonical immutable role identity across every storage purpose.
pub(super) fn role_identity_digest(account: &str, role_id: &str) -> String {
    digest(
        canonical_json(&json!([
            "rustok.storage.principal.aws-role.v1",
            "aws",
            account,
            role_id
        ]))
        .as_bytes(),
    )
}

fn valid_role_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 64
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_+=,.@-".contains(&b))
}

fn role_parts(arn: &str) -> Option<(&str, &str)> {
    let (account, path) = arn.strip_prefix("arn:aws:iam::")?.split_once(":role/")?;
    if account.len() != 12
        || !account.bytes().all(|b| b.is_ascii_digit())
        || path.len() > 512
        || !path.split('/').all(valid_role_segment)
    {
        return None;
    }
    Some((account, path.rsplit('/').next()?))
}

fn valid_bucket(bucket: &str) -> bool {
    // Deliberately conservative: no dotted names, access points, aliases
    // or wildcard characters in this fixed commercial-AWS adapter.
    (3..=63).contains(&bucket.len())
        && bucket
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bucket
            .as_bytes()
            .last()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bucket
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !bucket.starts_with("xn--")
        && !bucket.starts_with("sthree-")
        && !bucket.starts_with("amzn-s3-demo-")
        && !["-s3alias", "--ol-s3", ".mrap", "--x-s3", "--table-s3"]
            .iter()
            .any(|suffix| bucket.ends_with(*suffix))
}

fn valid_region(region: &str) -> bool {
    // Only commercial AWS endpoints. Reject arbitrary URL components.
    let parts: Vec<_> = region.split('-').collect();
    parts.len() == 3
        && ["us", "eu", "ap", "sa", "ca", "me", "af", "il", "mx"].contains(&parts[0])
        && !parts[1].is_empty()
        && parts[1].bytes().all(|b| b.is_ascii_lowercase())
        && !parts[2].is_empty()
        && parts[2].bytes().all(|b| b.is_ascii_digit())
        && !region.starts_with("us-gov-")
        && !region.starts_with("us-iso")
}

/// Reviewed non-secret target; the role identity and request commitments
/// must be registered by the owner before any actual dispatch.
#[derive(Clone, Debug)]
pub struct AwsStsGenerationPlan {
    role_arn: String,
    role_id: String,
    issuer_role_id: String,
    trust_policy: Value,
    bucket: String,
    region: String,
}

impl AwsStsGenerationPlan {
    pub fn new(
        role_arn: String,
        role_id: String,
        issuer_role_id: String,
        trust_policy: Value,
        bucket: String,
        region: String,
    ) -> Result<Self, StorageCredentialProviderError> {
        if role_parts(&role_arn).is_none()
            || !valid_role_id(&role_id)
            || !valid_role_id(&issuer_role_id)
            || role_id == issuer_role_id
            || !trust_policy.is_object()
            || canonical_json(&trust_policy).len() > 32 * 1024
            || !valid_bucket(&bucket)
            || !valid_region(&region)
        {
            return Err(StorageCredentialProviderError);
        }
        Ok(Self {
            role_arn,
            role_id,
            issuer_role_id,
            trust_policy,
            bucket,
            region,
        })
    }

    /// Canonical immutable identity v1: SHA-256 of compact JSON array.
    /// No role name, target, purpose, trust policy or mutable ARN path.
    pub fn principal_identity_digest(&self) -> Result<String, StorageCredentialProviderError> {
        let (account, _) = role_parts(&self.role_arn).ok_or(StorageCredentialProviderError)?;
        Ok(role_identity_digest(account, &self.role_id))
    }

    fn session_policy(&self) -> Result<String, StorageCredentialProviderError> {
        let (account, _) = role_parts(&self.role_arn).ok_or(StorageCredentialProviderError)?;
        let resource = format!("arn:aws:s3:::{}/{}*", self.bucket, GENERATION_PREFIX);
        Ok(canonical_json(&json!({
            "Version": "2012-10-17",
            "Statement": [
                {"Effect":"Allow","Action":OBJECT_ACTIONS,"Resource":resource},
                {"Effect":"Deny","NotAction":OBJECT_ACTIONS,"Resource":"*"},
                {"Effect":"Deny","Action":OBJECT_ACTIONS,"NotResource":resource},
                {"Effect":"Deny","Action":OBJECT_ACTIONS,"Resource":"*",
                    "Condition":{"StringNotEquals":{"s3:ResourceAccount":account}}}
            ]
        })))
    }

    /// Domain-separated exact request digest; excludes only the digest field
    /// itself and secret material. The issuance UUID binds the STS session.
    pub fn request_digest(
        &self,
        request: &StorageCredentialIssuance,
    ) -> Result<String, StorageCredentialProviderError> {
        let identity = self.principal_identity_digest()?;
        Ok(digest(
            canonical_json(&json!([
                "rustok.storage.aws-sts-generation-request.v1",
                request.issuance_id.to_string(),
                request.principal_id.to_string(),
                request.drain_id.to_string(),
                request.plan_id.to_string(),
                request.issuer_id.to_string(),
                identity,
                self.role_arn,
                self.issuer_role_id,
                digest(canonical_json(&self.trust_policy).as_bytes()),
                self.bucket,
                self.region,
                GENERATION_PREFIX,
                SESSION_SECONDS,
                self.session_policy()?,
            ]))
            .as_bytes(),
        ))
    }

    fn verify_role(&self, response: &Value) -> Result<(), StorageCredentialProviderError> {
        let role = response.get("Role").ok_or(StorageCredentialProviderError)?;
        if role.get("Arn").and_then(Value::as_str) != Some(self.role_arn.as_str())
            || role.get("RoleId").and_then(Value::as_str) != Some(self.role_id.as_str())
            || role
                .get("AssumeRolePolicyDocument")
                .map(canonical_json)
                .as_deref()
                != Some(canonical_json(&self.trust_policy).as_str())
        {
            return Err(StorageCredentialProviderError);
        }
        Ok(())
    }

    fn verify_issuer(&self, response: &Value) -> Result<(), StorageCredentialProviderError> {
        let (account, _) = role_parts(&self.role_arn).ok_or(StorageCredentialProviderError)?;
        let user_id = response
            .get("UserId")
            .and_then(Value::as_str)
            .ok_or(StorageCredentialProviderError)?;
        let arn = response
            .get("Arn")
            .and_then(Value::as_str)
            .ok_or(StorageCredentialProviderError)?;
        let prefix = format!("arn:aws:sts::{account}:assumed-role/");
        let (id, session) = user_id
            .split_once(':')
            .ok_or(StorageCredentialProviderError)?;
        let (name, arn_session) = arn
            .strip_prefix(&prefix)
            .and_then(|v| v.split_once('/'))
            .ok_or(StorageCredentialProviderError)?;
        if response.get("Account").and_then(Value::as_str) != Some(account)
            || id != self.issuer_role_id
            || !valid_role_segment(name)
            || session != arn_session
            || !valid_role_segment(session)
        {
            return Err(StorageCredentialProviderError);
        }
        Ok(())
    }
}

/// Deployment-pinned AWS CLI v2 executable. The deployment must also make
/// its installation and parent directories immutable to untrusted writers.
#[derive(Debug)]
pub struct AwsStsCli {
    executable: PathBuf,
    executable_digest: String,
}

impl AwsStsCli {
    pub fn new(
        executable: PathBuf,
        executable_digest: String,
    ) -> Result<Self, StorageCredentialProviderError> {
        if !cfg!(target_os = "linux")
            || !executable.is_absolute()
            || !crate::installation::valid_digest(&executable_digest)
        {
            return Err(StorageCredentialProviderError);
        }
        Ok(Self {
            executable,
            executable_digest,
        })
    }

    async fn verify_executable(&self) -> Result<(), StorageCredentialProviderError> {
        let metadata = tokio::fs::symlink_metadata(&self.executable)
            .await
            .map_err(|_| StorageCredentialProviderError)?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(StorageCredentialProviderError);
        }
        let mut file = tokio::fs::File::open(&self.executable)
            .await
            .map_err(|_| StorageCredentialProviderError)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buffer)
                .await
                .map_err(|_| StorageCredentialProviderError)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }
        if format!("sha256:{}", hex::encode(hasher.finalize())) != self.executable_digest {
            return Err(StorageCredentialProviderError);
        }
        Ok(())
    }

    async fn call(
        &self,
        bootstrap: &AwsStsBootstrapCredentials,
        region: &str,
        endpoint: &str,
        args: &[&str],
    ) -> Result<Vec<u8>, StorageCredentialProviderError> {
        self.verify_executable().await?;
        // Explicit short-lived bootstrap session only: no ambient profiles,
        // credential_process, chained role resolution or IMDS fallback.
        let mut command = Command::new(&self.executable);
        command
            .env_clear()
            .env("AWS_CONFIG_FILE", "/dev/null")
            .env("AWS_SHARED_CREDENTIALS_FILE", "/dev/null")
            .env("AWS_ACCESS_KEY_ID", bootstrap.access_key_id.expose_secret())
            .env(
                "AWS_SECRET_ACCESS_KEY",
                bootstrap.secret_access_key.expose_secret(),
            )
            .env("AWS_SESSION_TOKEN", bootstrap.session_token.expose_secret())
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("AWS_MAX_ATTEMPTS", "1")
            .env("AWS_RETRY_MODE", "standard")
            .env("AWS_PAGER", "")
            .env("AWS_CLI_AUTO_PROMPT", "off")
            .args([
                "--no-cli-pager",
                "--no-cli-auto-prompt",
                "--output",
                "json",
                "--region",
                region,
                "--endpoint-url",
                endpoint,
            ])
            .args(args);
        // Every IAM/STS operation (including generation credentials) gets
        // the same bounded process-group transport. Timeout drops its guard.
        tokio::time::timeout(
            CALL_TIMEOUT,
            crate::storage_process::run(command, None, MAX_RESPONSE, 0),
        )
        .await
        .map_err(|_| StorageCredentialProviderError)?
        .map_err(|_| StorageCredentialProviderError)
    }
}

/// Only a temporary session of the independently provisioned issuer role.
/// No Debug, Clone, serde or persistence for the bootstrap secret values.
pub struct AwsStsBootstrapCredentials {
    access_key_id: SecretString,
    secret_access_key: SecretString,
    session_token: SecretString,
}

impl AwsStsBootstrapCredentials {
    pub fn new(
        access_key_id: SecretString,
        secret_access_key: SecretString,
        session_token: SecretString,
    ) -> Result<Self, StorageCredentialProviderError> {
        if !access_key_id.expose_secret().starts_with("ASIA")
            || [
                access_key_id.expose_secret(),
                secret_access_key.expose_secret(),
                session_token.expose_secret(),
            ]
            .iter()
            .any(|v| v.is_empty() || v.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            return Err(StorageCredentialProviderError);
        }
        Ok(Self {
            access_key_id,
            secret_access_key,
            session_token,
        })
    }
}

/// Returned only after owner response admission. No Debug/Clone/serde;
/// consumers must explicitly expose the secrets to their storage client.
pub struct AwsStsGenerationCredential {
    access_key_id: SecretString,
    secret_access_key: SecretString,
    session_token: SecretString,
    expires_at: DateTime<Utc>,
}

impl AwsStsGenerationCredential {
    pub fn access_key_id(&self) -> &SecretString {
        &self.access_key_id
    }
    pub fn secret_access_key(&self) -> &SecretString {
        &self.secret_access_key
    }
    pub fn session_token(&self) -> &SecretString {
        &self.session_token
    }
    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }
    pub fn ensure_unexpired(&self) -> Result<(), StorageCredentialProviderError> {
        if self.expires_at <= Utc::now() {
            return Err(StorageCredentialProviderError);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AssumeRoleResponse {
    assumed_role_user: AssumedRoleUser,
    credentials: WireCredentials,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AssumedRoleUser {
    assumed_role_id: String,
    arn: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WireCredentials {
    access_key_id: String,
    secret_access_key: String,
    session_token: String,
    expiration: DateTime<Utc>,
}

fn parse_response(
    plan: &AwsStsGenerationPlan,
    session: &str,
    response: AssumeRoleResponse,
    started_at: DateTime<Utc>,
    observed_at: DateTime<Utc>,
) -> Result<AwsStsGenerationCredential, StorageCredentialProviderError> {
    let (account, name) = role_parts(&plan.role_arn).ok_or(StorageCredentialProviderError)?;
    let expected_id = format!("{}:{session}", plan.role_id);
    let expected_arn = format!("arn:aws:sts::{account}:assumed-role/{name}/{session}");
    let c = response.credentials;
    if response.assumed_role_user.assumed_role_id != expected_id
        || response.assumed_role_user.arn != expected_arn
        || !c.access_key_id.starts_with("ASIA")
        || [&c.access_key_id, &c.secret_access_key, &c.session_token]
            .iter()
            .any(|v| v.is_empty() || v.chars().any(|c| c.is_control() || c.is_whitespace()))
        || observed_at < started_at
        || c.expiration <= observed_at + TimeDelta::seconds(60)
        || c.expiration > started_at + TimeDelta::seconds(SESSION_SECONDS + 30)
    {
        return Err(StorageCredentialProviderError);
    }
    Ok(AwsStsGenerationCredential {
        access_key_id: SecretString::from(c.access_key_id),
        secret_access_key: SecretString::from(c.secret_access_key),
        session_token: SecretString::from(c.session_token),
        expires_at: c.expiration,
    })
}

// Private adapter: its production entry point cannot invoke issue_once
// without the owner's fresh reservation and private dispatch permit.
struct AwsProvider<'a> {
    plan: &'a AwsStsGenerationPlan,
    cli: &'a AwsStsCli,
    bootstrap: &'a AwsStsBootstrapCredentials,
}

impl AwsProvider<'_> {
    async fn verify_role(&self) -> Result<(), StorageCredentialProviderError> {
        let (_, name) = role_parts(&self.plan.role_arn).ok_or(StorageCredentialProviderError)?;
        let output = self
            .cli
            .call(
                self.bootstrap,
                "us-east-1",
                IAM_ENDPOINT,
                &["iam", "get-role", "--role-name", name],
            )
            .await?;
        let role: Value =
            serde_json::from_slice(&output).map_err(|_| StorageCredentialProviderError)?;
        self.plan.verify_role(&role)
    }
}

#[async_trait::async_trait]
impl StorageCredentialProvider for AwsProvider<'_> {
    type Credential = AwsStsGenerationCredential;

    async fn issue_once(
        &self,
        request: &StorageCredentialIssuance,
        identity_digest: &str,
    ) -> Result<Self::Credential, StorageCredentialProviderError> {
        if self.plan.principal_identity_digest()? != identity_digest
            || self.plan.request_digest(request)? != request.request_digest
        {
            return Err(StorageCredentialProviderError);
        }
        let endpoint = format!("https://sts.{}.amazonaws.com", self.plan.region);
        let issuer = self
            .cli
            .call(
                self.bootstrap,
                &self.plan.region,
                &endpoint,
                &["sts", "get-caller-identity"],
            )
            .await?;
        self.plan.verify_issuer(
            &serde_json::from_slice(&issuer).map_err(|_| StorageCredentialProviderError)?,
        )?;
        self.verify_role().await?;
        let session = format!("rustok-{}", request.issuance_id.simple());
        let policy = self.plan.session_policy()?;
        let started_at = Utc::now();
        let output = self
            .cli
            .call(
                self.bootstrap,
                &self.plan.region,
                &endpoint,
                &[
                    "sts",
                    "assume-role",
                    "--role-arn",
                    &self.plan.role_arn,
                    "--role-session-name",
                    &session,
                    "--duration-seconds",
                    "900",
                    "--policy",
                    &policy,
                ],
            )
            .await?;
        let response =
            serde_json::from_slice(&output).map_err(|_| StorageCredentialProviderError)?;
        let credential = parse_response(self.plan, &session, response, started_at, Utc::now())?;
        // A recreated role or changed reviewed trust document is a denied
        // response, not evidence that the remote session never existed.
        self.verify_role().await?;
        credential.ensure_unexpired()?;
        Ok(credential)
    }
}

impl ArtifactStorageCutoverService {
    /// Offline maintenance only. Never invoke this from a browser/tenant
    /// command or a legacy runtime. The broker journals uncertain effects.
    pub async fn issue_aws_generation_credential(
        &self,
        request: StorageCredentialIssuance,
        plan: &AwsStsGenerationPlan,
        cli: &AwsStsCli,
        bootstrap: &AwsStsBootstrapCredentials,
    ) -> Result<AwsStsGenerationCredential, ModuleInstallationError> {
        // Reject an inconsistent request before spending an issuance UUID.
        if plan.request_digest(&request).map_err(super::store_error)? != request.request_digest {
            return Err(super::conflict(
                "AWS generation credential request commitment mismatch",
            ));
        }
        // Classify the concrete generation issuer before any STS dispatch.
        // A permanent purpose claim is not a credential or provider proof.
        let (tx, backend) = self.transaction().await?;
        super::lock_credential_fence_drain(&tx, backend, request.drain_id).await?;
        let target = plan
            .principal_identity_digest()
            .map_err(super::store_error)?;
        let account = role_parts(&plan.role_arn)
            .ok_or_else(|| super::conflict("invalid AWS role"))?
            .0;
        let issuer = role_identity_digest(account, &plan.issuer_role_id);
        super::principal_purpose::bind_generation_issuer_on(
            &tx, backend, &request, &target, &issuer,
        )
        .await
        .map_err(super::store_error)?;
        tx.commit().await.map_err(super::store_error)?;
        let provider = AwsProvider {
            plan,
            cli,
            bootstrap,
        };
        let credential = self
            .issue_storage_credential_once(request, &provider, Some(&issuer))
            .await?;
        credential.ensure_unexpired().map_err(super::store_error)?;
        Ok(credential)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn plan() -> AwsStsGenerationPlan {
        AwsStsGenerationPlan::new(
            "arn:aws:iam::123456789012:role/path/generation".into(),
            "AROA12345678901234567".into(),
            "AROA98765432109876543".into(),
            json!({"Version":"2012-10-17","Statement":[]}),
            "generation-bucket".into(),
            "eu-west-1".into(),
        )
        .unwrap()
    }

    #[test]
    fn exact_identity_and_request_commitments() {
        let plan = plan();
        let mut request = StorageCredentialIssuance {
            issuance_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            drain_id: Uuid::new_v4(),
            plan_id: Uuid::new_v4(),
            request_digest: String::new(),
            issuer_id: Uuid::new_v4(),
        };
        let identity = plan.principal_identity_digest().unwrap();
        request.request_digest = plan.request_digest(&request).unwrap();
        assert_eq!(
            request.request_digest,
            plan.request_digest(&request).unwrap()
        );
        let mut other = plan.clone();
        other.role_arn = "arn:aws:iam::123456789012:role/recreated".into();
        assert_eq!(identity, other.principal_identity_digest().unwrap());
        assert_ne!(
            request.request_digest,
            other.request_digest(&request).unwrap()
        );
        other.role_id = "AROA11111111111111111".into();
        assert_ne!(identity, other.principal_identity_digest().unwrap());
        let mut other = plan.clone();
        other.bucket = "different-bucket".into();
        assert_ne!(
            request.request_digest,
            other.request_digest(&request).unwrap()
        );
        let mut other = plan.clone();
        other.trust_policy = json!({"Statement":[{"Effect":"Allow"}]});
        assert_ne!(
            request.request_digest,
            other.request_digest(&request).unwrap()
        );
        let before = request.request_digest.clone();
        request.issuance_id = Uuid::new_v4();
        assert_ne!(before, plan.request_digest(&request).unwrap());
        assert!(
            AwsStsGenerationPlan::new(
                plan.role_arn.clone(),
                plan.role_id.clone(),
                plan.issuer_role_id.clone(),
                plan.trust_policy.clone(),
                "bad*bucket".into(),
                "eu-west-1".into()
            )
            .is_err()
        );
    }

    #[test]
    fn role_and_issuer_readback_reject_drift() {
        let plan = plan();
        let mut role = json!({"Role":{"Arn":plan.role_arn,"RoleId":plan.role_id,
            "AssumeRolePolicyDocument":plan.trust_policy}});
        assert!(plan.verify_role(&role).is_ok());
        role["Role"]["RoleId"] = json!("AROA11111111111111111");
        assert!(plan.verify_role(&role).is_err());
        role["Role"]["RoleId"] = json!(plan.role_id);
        role["Role"]["AssumeRolePolicyDocument"]["Statement"] = json!([{"Effect":"Allow"}]);
        assert!(plan.verify_role(&role).is_err());
        let mut issuer = json!({"Account":"123456789012",
            "UserId":format!("{}:bootstrap",plan.issuer_role_id),
            "Arn":"arn:aws:sts::123456789012:assumed-role/issuer/bootstrap"});
        assert!(plan.verify_issuer(&issuer).is_ok());
        issuer["UserId"] = json!(format!("{}:bootstrap", plan.role_id));
        assert!(plan.verify_issuer(&issuer).is_err());
    }

    #[test]
    fn session_policy_has_explicit_denials_and_exact_prefix() {
        let plan = plan();
        let policy: Value = serde_json::from_str(&plan.session_policy().unwrap()).unwrap();
        assert!(plan.session_policy().unwrap().len() <= 2048);
        let statements = policy["Statement"].as_array().unwrap();
        assert_eq!(
            statements[0]["Resource"],
            json!("arn:aws:s3:::generation-bucket/module-artifact/objects/platform/generations/*")
        );
        assert_eq!(statements[1]["NotAction"], json!(OBJECT_ACTIONS));
        assert_eq!(statements[1]["Effect"], "Deny");
        assert_eq!(statements[2]["NotResource"], statements[0]["Resource"]);
        assert_eq!(statements[2]["Effect"], "Deny");
        assert_eq!(statements[3]["Effect"], "Deny");
        assert_eq!(
            statements[3]["Condition"]["StringNotEquals"]["s3:ResourceAccount"],
            "123456789012"
        );
    }

    fn response(plan: &AwsStsGenerationPlan, expiry: DateTime<Utc>) -> AssumeRoleResponse {
        AssumeRoleResponse {
            assumed_role_user: AssumedRoleUser {
                assumed_role_id: format!("{}:rustok-test", plan.role_id),
                arn: "arn:aws:sts::123456789012:assumed-role/generation/rustok-test".into(),
            },
            credentials: WireCredentials {
                access_key_id: "ASIA_TEST".into(),
                secret_access_key: "test".into(),
                session_token: "test".into(),
                expiration: expiry,
            },
        }
    }

    #[test]
    fn response_requires_exact_assumed_role_id_arn_and_bounded_expiry() {
        let plan = plan();
        let now = Utc::now();
        let expiry = now + TimeDelta::seconds(900);
        assert!(parse_response(&plan, "rustok-test", response(&plan, expiry), now, now).is_ok());
        let mut wrong = response(&plan, expiry);
        wrong.assumed_role_user.assumed_role_id = "AROA11111111111111111:rustok-test".into();
        assert!(parse_response(&plan, "rustok-test", wrong, now, now).is_err());
        let mut wrong = response(&plan, expiry);
        wrong.assumed_role_user.arn =
            "arn:aws:sts::123456789012:assumed-role/generation/other".into();
        assert!(parse_response(&plan, "rustok-test", wrong, now, now).is_err());
        assert!(
            parse_response(
                &plan,
                "rustok-test",
                response(&plan, now + TimeDelta::seconds(3600)),
                now,
                now
            )
            .is_err()
        );
        assert!(parse_response(&plan, "rustok-test", response(&plan, now), now, now).is_err());
    }
}
