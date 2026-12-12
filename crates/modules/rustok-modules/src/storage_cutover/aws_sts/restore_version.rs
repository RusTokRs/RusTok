//! Concrete STS issuance for a single committed exact-version attempt.
//! This is not a production IAM administrator or quiescence verifier.
use super::*;
mod restore_fence;
use crate::{
    ArtifactDataError, ArtifactDataRestoreVersionAttempt, ArtifactDataRestoreVersionIdentity,
    AwsRestoreVersionCredential,
};
use restore_fence::ReviewedFence;

const READ_ACTIONS: &[&str] = &[
    "s3:GetBucketVersioning",
    "s3:GetLifecycleConfiguration",
    "s3:GetBucketObjectLockConfiguration",
    "s3:GetReplicationConfiguration",
    "s3:ListBucket",
    "s3:ListBucketVersions",
    "s3:ListBucketMultipartUploads",
];
const DELETE: &str = "s3:DeleteObjectVersion";
const MAX_POLICY: usize = 2048;

fn denied() -> ArtifactDataError {
    ArtifactDataError::RestorePrecondition
}
fn uncertain() -> ArtifactDataError {
    ArtifactDataError::Storage(
        "AWS restore version credential issuance outcome unconfirmed; retain admission".into(),
    )
}

/// No Clone or Debug, no public dispatch method. The concrete host issuer
/// is consumed by the owner service after its admission commits.
pub struct AwsStsRestoreVersionIssuer {
    role_arn: String,
    role_id: String,
    issuer_arn: String,
    issuer_id: String,
    cli: AwsStsCli,
    bootstrap: AwsStsBootstrapCredentials,
    fence: ReviewedFence,
}

impl AwsStsRestoreVersionIssuer {
    pub fn new(
        role_arn: String,
        role_id: String,
        issuer_arn: String,
        issuer_id: String,
        cli: AwsStsCli,
        bootstrap: AwsStsBootstrapCredentials,
        fence_plan: Value,
    ) -> Result<Self, ArtifactDataError> {
        let (account, _) = role_parts(&role_arn).ok_or_else(denied)?;
        let (issuer_account, _) = role_parts(&issuer_arn).ok_or_else(denied)?;
        if account != issuer_account
            || role_arn == issuer_arn
            || role_id == issuer_id
            || !valid_role_id(&role_id)
            || !valid_role_id(&issuer_id)
        {
            return Err(denied());
        }
        let fence = ReviewedFence::new(fence_plan)?;
        Ok(Self {
            role_arn,
            role_id,
            issuer_arn,
            issuer_id,
            cli,
            bootstrap,
            fence,
        })
    }

    pub fn role_arn(&self) -> &str {
        &self.role_arn
    }
    pub fn role_id(&self) -> &str {
        &self.role_id
    }
    pub fn issuer_arn(&self) -> &str {
        &self.issuer_arn
    }
    pub fn issuer_id(&self) -> &str {
        &self.issuer_id
    }
    pub fn executable_digest(&self) -> &str {
        &self.cli.executable_digest
    }
    pub fn fence_plan(&self) -> &Value {
        self.fence.plan()
    }

    pub(crate) fn principal_identity_digests(&self) -> Result<(String, String), ArtifactDataError> {
        let account = role_parts(&self.role_arn).ok_or_else(denied)?.0;
        Ok((
            role_identity_digest(account, &self.role_id),
            role_identity_digest(account, &self.issuer_id),
        ))
    }

    pub(crate) fn verify_fence_plan(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
        version_plan: &[u8],
    ) -> Result<(), ArtifactDataError> {
        self.fence.verify(
            attempt,
            &self.role_arn,
            &self.role_id,
            &self.trust_policy(),
            version_plan,
        )
    }

    /// Exact single trusted issuer, pinned by both ARN and immutable ID.
    pub fn trust_policy(&self) -> Value {
        json!({"Version":"2012-10-17","Statement":[{
            "Effect":"Allow","Action":"sts:AssumeRole",
            "Principal":{"AWS":self.issuer_arn},
            "Condition":{"StringLike":{"aws:userid":format!("{}:*", self.issuer_id)}}
        }]})
    }

    pub fn session_policy(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
    ) -> Result<String, ArtifactDataError> {
        let (account, _) = role_parts(&self.role_arn).ok_or_else(denied)?;
        if attempt.attempt_id.is_nil() || attempt.bucket_owner != account
            || !valid_bucket(&attempt.bucket) || !valid_region(&attempt.region)
            || attempt.storage_key.is_empty() || attempt.storage_key.len() > 256
            || !attempt.storage_key.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-_.~".contains(&b))
            || attempt.version_id.is_empty() || attempt.version_id == "null"
            || !attempt.version_id.bytes().all(|b| (33..=126).contains(&b))
            // IAM policy variables must never be interpolated from opaque IDs.
            || attempt.version_id.contains("${")
        {
            return Err(denied());
        }
        let bucket = format!("arn:aws:s3:::{}", attempt.bucket);
        let object = format!("{bucket}/{}", attempt.storage_key);
        let mut actions = READ_ACTIONS.to_vec();
        actions.push(DELETE);
        // Explicit denies also constrain direct resource-policy grants to
        // the session. Listing is bucket-wide metadata only; no GetObject.
        // StringNotEquals denies missing VersionId/ResourceAccount as well.
        let policy = canonical_json(&json!({
            "Version":"2012-10-17","Statement":[
                {"Effect":"Allow","Action":READ_ACTIONS,"Resource":bucket},
                {"Effect":"Allow","Action":DELETE,"Resource":object,
                    "Condition":{"StringEquals":{"s3:VersionId":attempt.version_id}}},
                {"Effect":"Deny","NotAction":actions,"Resource":"*"},
                {"Effect":"Deny","Action":READ_ACTIONS,"NotResource":bucket},
                {"Effect":"Deny","Action":DELETE,"NotResource":object},
                {"Effect":"Deny","Action":DELETE,"Resource":"*",
                    "Condition":{"StringNotEquals":{"s3:VersionId":attempt.version_id}}},
                {"Effect":"Deny","Action":actions,"Resource":"*",
                    "Condition":{"StringNotEquals":{"s3:ResourceAccount":account}}}
            ]
        }));
        if policy.len() > MAX_POLICY {
            return Err(denied());
        }
        Ok(policy)
    }

    pub fn request_digest(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
    ) -> Result<String, ArtifactDataError> {
        if self.fence.digest() != attempt.fence_digest {
            return Err(denied());
        }
        Ok(digest(
            canonical_json(&json!([
                "rustok.storage.aws-sts-restore-version-request.v2",
                attempt,
                self.role_arn,
                self.role_id,
                self.issuer_arn,
                self.issuer_id,
                self.cli.executable_digest,
                self.trust_policy(),
                self.fence.digest(),
                SESSION_SECONDS,
                self.session_policy(attempt)?
            ]))
            .as_bytes(),
        ))
    }

    async fn call(
        &self,
        region: &str,
        endpoint: &str,
        args: &[&str],
    ) -> Result<Vec<u8>, ArtifactDataError> {
        self.cli
            .call(&self.bootstrap, region, endpoint, args)
            .await
            .map_err(|_| uncertain())
    }

    async fn verify_role(&self) -> Result<(), ArtifactDataError> {
        let (_, name) = role_parts(&self.role_arn).ok_or_else(denied)?;
        let raw = self
            .call(
                "us-east-1",
                IAM_ENDPOINT,
                &["iam", "get-role", "--role-name", name],
            )
            .await?;
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct RoleResponse {
            role: Role,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Role {
            arn: String,
            role_id: String,
            assume_role_policy_document: Value,
        }
        let response: RoleResponse = serde_json::from_slice(&raw).map_err(|_| uncertain())?;
        if response.role.arn != self.role_arn
            || response.role.role_id != self.role_id
            || canonical_json(&response.role.assume_role_policy_document)
                != canonical_json(&self.trust_policy())
        {
            return Err(uncertain());
        }
        Ok(())
    }

    async fn verify_live_fence(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
    ) -> Result<(), ArtifactDataError> {
        let endpoint = format!("https://s3.{}.amazonaws.com", attempt.region);
        let raw = self
            .call(
                &attempt.region,
                &endpoint,
                &[
                    "s3api",
                    "get-bucket-policy",
                    "--bucket",
                    &attempt.bucket,
                    "--expected-bucket-owner",
                    &attempt.bucket_owner,
                ],
            )
            .await?;
        self.fence.verify_readback(&raw)
    }

    fn verify_issuer(&self, raw: &[u8]) -> Result<(), ArtifactDataError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Caller {
            account: String,
            arn: String,
            user_id: String,
        }
        let caller: Caller = serde_json::from_slice(raw).map_err(|_| uncertain())?;
        let (account, name) = role_parts(&self.issuer_arn).ok_or_else(denied)?;
        let (id, session) = caller.user_id.split_once(':').ok_or_else(uncertain)?;
        if caller.account != account
            || id != self.issuer_id
            || !valid_role_segment(session)
            || caller.arn != format!("arn:aws:sts::{account}:assumed-role/{name}/{session}")
        {
            return Err(uncertain());
        }
        Ok(())
    }

    pub(crate) async fn issue_once(
        self,
        identity: &ArtifactDataRestoreVersionIdentity,
        expected_digest: &str,
    ) -> Result<AwsRestoreVersionCredential, ArtifactDataError> {
        let attempt = &identity.attempt;
        if self.request_digest(attempt)? != expected_digest {
            return Err(uncertain());
        }
        let policy = self.session_policy(attempt)?;
        let endpoint = format!("https://sts.{}.amazonaws.com", attempt.region);
        let caller = self
            .call(&attempt.region, &endpoint, &["sts", "get-caller-identity"])
            .await?;
        self.verify_issuer(&caller)?;
        self.verify_role().await?;
        self.verify_live_fence(attempt).await?;
        let session = format!("rustok-restore-{}", attempt.attempt_id.simple());
        let start = Utc::now();
        let raw = self
            .call(
                &attempt.region,
                &endpoint,
                &[
                    "sts",
                    "assume-role",
                    "--role-arn",
                    &self.role_arn,
                    "--role-session-name",
                    &session,
                    "--duration-seconds",
                    "900",
                    "--policy",
                    &policy,
                ],
            )
            .await?;
        let response: AssumeRoleResponse = serde_json::from_slice(&raw).map_err(|_| uncertain())?;
        let (account, name) = role_parts(&self.role_arn).ok_or_else(denied)?;
        let now = Utc::now();
        let c = response.credentials;
        if response.assumed_role_user.assumed_role_id != format!("{}:{session}", self.role_id)
            || response.assumed_role_user.arn
                != format!("arn:aws:sts::{account}:assumed-role/{name}/{session}")
            || now < start
            || c.expiration <= now + TimeDelta::seconds(60)
            || c.expiration > start + TimeDelta::seconds(SESSION_SECONDS + 30)
        {
            return Err(uncertain());
        }
        self.verify_role().await?;
        self.verify_live_fence(attempt).await?;
        AwsRestoreVersionCredential::new(
            attempt.attempt_id,
            SecretString::from(c.access_key_id),
            SecretString::from(c.secret_access_key),
            SecretString::from(c.session_token),
            c.expiration,
        )
        .map_err(|_| uncertain())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn issuer() -> AwsStsRestoreVersionIssuer {
        AwsStsRestoreVersionIssuer::new(
            "arn:aws:iam::123456789012:role/cleanup".into(),
            "AROAABCDEFGHIJKLMNOP".into(),
            "arn:aws:iam::123456789012:role/issuer".into(),
            "AROAQRSTUVWXYZABCDEF".into(),
            AwsStsCli::new("/fixture/aws".into(), format!("sha256:{}", "a".repeat(64))).unwrap(),
            AwsStsBootstrapCredentials::new("ASIAFIXTURE".into(), "secret".into(), "token".into())
                .unwrap(),
            restore_fence::fixture_plan(),
        )
        .unwrap()
    }
    fn attempt() -> ArtifactDataRestoreVersionAttempt {
        ArtifactDataRestoreVersionAttempt {
            attempt_id: Uuid::new_v4(),
            executor_id: Uuid::new_v4(),
            bucket_owner: "123456789012".into(),
            bucket: "fixture-bucket".into(),
            region: "eu-west-1".into(),
            storage_key: "fixture/key".into(),
            version_id: "opaque+version/*?".into(),
            delete_marker: false,
            plan_digest: format!("sha256:{}", "a".repeat(64)),
            fence_digest: issuer().fence.digest().to_owned(),
            deployment_digest: format!("sha256:{}", "c".repeat(64)),
        }
    }

    #[test]
    fn exact_version_policy_and_commitment() {
        let issuer = issuer();
        let mut attempt = attempt();
        let policy: Value =
            serde_json::from_str(&issuer.session_policy(&attempt).unwrap()).unwrap();
        let statements = policy["Statement"].as_array().unwrap();
        assert_eq!(statements[1]["Action"], DELETE);
        assert_eq!(
            statements[1]["Resource"],
            "arn:aws:s3:::fixture-bucket/fixture/key"
        );
        assert_eq!(
            statements[1]["Condition"]["StringEquals"]["s3:VersionId"],
            attempt.version_id
        );
        assert_eq!(
            statements[5]["Condition"]["StringNotEquals"]["s3:VersionId"],
            attempt.version_id
        );
        assert!(!policy.to_string().contains("\"s3:DeleteObject\""));
        let digest = issuer.request_digest(&attempt).unwrap();
        attempt.attempt_id = Uuid::new_v4();
        assert_ne!(issuer.request_digest(&attempt).unwrap(), digest);
        attempt.storage_key = "fixture/*".into();
        assert!(issuer.session_policy(&attempt).is_err());
        attempt.storage_key = "fixture/key".into();
        attempt.version_id = "${aws:userid}".into();
        assert!(issuer.session_policy(&attempt).is_err());
        attempt.version_id = "v".repeat(2048);
        assert!(issuer.session_policy(&attempt).is_err());
    }

    #[test]
    fn issuer_identity_is_exact_and_duplicate_fields_denied() {
        let issuer = issuer();
        let mut caller = json!({"Account":"123456789012","Arn":"arn:aws:sts::123456789012:assumed-role/issuer/session",
            "UserId":"AROAQRSTUVWXYZABCDEF:session"});
        assert!(
            issuer
                .verify_issuer(&serde_json::to_vec(&caller).unwrap())
                .is_ok()
        );
        caller["Arn"] = json!("arn:aws:sts::123456789012:assumed-role/other/session");
        assert!(
            issuer
                .verify_issuer(&serde_json::to_vec(&caller).unwrap())
                .is_err()
        );
    }
}
