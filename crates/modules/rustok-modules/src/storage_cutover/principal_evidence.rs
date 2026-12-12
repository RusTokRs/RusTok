//! Verify an independently signed, deployment-bound AWS principal review.
//! The signing key and AWS review credentials belong to the external verifier,
//! never to this owner. A valid signature authenticates its decision, not AWS
//! state by itself.
use super::{
    AwsStoragePrincipalChange, AwsStoragePrincipalChangeAuthorizer, AwsStoragePrincipalHistory,
    AwsStoragePrincipalHistoryAuthorizer, conflict, principal_history, store_error,
};
use crate::ModuleInstallationError;
use chrono::Utc;
use ed25519_dalek::{Signature, VerifyingKey};
use sea_orm::DatabaseTransaction;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const DOMAIN: &str = "rustok.storage.aws-principal-review.v1";
const MAX_VALID_SECONDS: i64 = 900;
const MAX_EVIDENCE_BYTES: usize = 16 * 1024 * 1024;

fn denied() -> ModuleInstallationError {
    conflict("independent AWS storage principal evidence is invalid or expired")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwsStoragePrincipalEvidenceKind {
    History,
    Change,
}

/// Exact signed decision. Times are Unix seconds; no private key or AWS secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwsStoragePrincipalEvidence {
    pub deployment_id: Uuid,
    pub attestor_id: Uuid,
    pub evidence_id: Uuid,
    pub kind: AwsStoragePrincipalEvidenceKind,
    pub request_digest: String,
    pub evidence_digest: String,
    pub issued_at: i64,
    pub expires_at: i64,
}

impl AwsStoragePrincipalEvidence {
    pub fn for_history(
        deployment_id: Uuid,
        request: &AwsStoragePrincipalHistory,
        issued_at: i64,
        expires_at: i64,
    ) -> Result<Self, ModuleInstallationError> {
        Ok(Self {
            deployment_id,
            attestor_id: request.attestor_id,
            evidence_id: request.evidence_id,
            kind: AwsStoragePrincipalEvidenceKind::History,
            request_digest: principal_history::history_request_digest(request)?,
            evidence_digest: request.evidence_digest.clone(),
            issued_at,
            expires_at,
        })
    }

    pub fn for_change(
        deployment_id: Uuid,
        request: &AwsStoragePrincipalChange,
        issued_at: i64,
        expires_at: i64,
    ) -> Result<Self, ModuleInstallationError> {
        Ok(Self {
            deployment_id,
            attestor_id: request.attestor_id,
            evidence_id: request.evidence_id,
            kind: AwsStoragePrincipalEvidenceKind::Change,
            request_digest: principal_history::change_request_digest(request)?,
            evidence_digest: request.evidence_digest.clone(),
            issued_at,
            expires_at,
        })
    }

    /// Wire format: compact UTF-8 JSON array, domain then deployment, attestor,
    /// evidence ID, operation kind, request digest, evidence digest and times.
    /// The signature is over these bytes, not an untyped caller-supplied hash.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, ModuleInstallationError> {
        if self.deployment_id.is_nil()
            || self.attestor_id.is_nil()
            || self.evidence_id.is_nil()
            || !crate::installation::valid_digest(&self.request_digest)
            || !crate::installation::valid_digest(&self.evidence_digest)
            || self.issued_at <= 0
            || !self
                .expires_at
                .checked_sub(self.issued_at)
                .is_some_and(|seconds| (1..=MAX_VALID_SECONDS).contains(&seconds))
        {
            return Err(denied());
        }
        serde_json::to_vec(&(
            DOMAIN,
            self.deployment_id,
            self.attestor_id,
            self.evidence_id,
            self.kind,
            &self.request_digest,
            &self.evidence_digest,
            self.issued_at,
            self.expires_at,
        ))
        .map_err(store_error)
    }
}

/// Offline owner adapter. Construct only from deployment-pinned trust settings
/// and the externally produced decision, never from a request-selected key.
/// Keep the signed decision and exact review bytes in independent durable
/// evidence storage; the owner journal retains the evidence digest and ID.
pub struct AwsStoragePrincipalEvidenceVerifier {
    deployment_id: Uuid,
    attestor_id: Uuid,
    key: VerifyingKey,
    evidence: AwsStoragePrincipalEvidence,
    signature: Signature,
}

impl AwsStoragePrincipalEvidenceVerifier {
    pub fn new(
        deployment_id: Uuid,
        attestor_id: Uuid,
        trusted_public_key: [u8; 32],
        evidence: AwsStoragePrincipalEvidence,
        signature: [u8; 64],
        review_bytes: &[u8],
    ) -> Result<Self, ModuleInstallationError> {
        let key = VerifyingKey::from_bytes(&trusted_public_key).map_err(|_| denied())?;
        if key.is_weak()
            || deployment_id.is_nil()
            || attestor_id.is_nil()
            || review_bytes.is_empty()
            || review_bytes.len() > MAX_EVIDENCE_BYTES
            || crate::installation::sha256_digest(review_bytes) != evidence.evidence_digest
        {
            return Err(denied());
        }
        let verifier = Self {
            deployment_id,
            attestor_id,
            key,
            evidence,
            signature: Signature::from_bytes(&signature),
        };
        verifier.verify_at(&verifier.evidence, Utc::now().timestamp())?;
        Ok(verifier)
    }

    fn verify_at(
        &self,
        expected: &AwsStoragePrincipalEvidence,
        now: i64,
    ) -> Result<(), ModuleInstallationError> {
        if &self.evidence != expected
            || expected.deployment_id != self.deployment_id
            || expected.attestor_id != self.attestor_id
            || now < expected.issued_at
            || now >= expected.expires_at
        {
            return Err(denied());
        }
        self.key
            .verify_strict(&expected.signing_bytes()?, &self.signature)
            .map_err(|_| denied())
    }
}

#[async_trait::async_trait]
impl AwsStoragePrincipalHistoryAuthorizer for AwsStoragePrincipalEvidenceVerifier {
    async fn authorize_history_on(
        &self,
        _transaction: &DatabaseTransaction,
        request: &AwsStoragePrincipalHistory,
    ) -> Result<(), ModuleInstallationError> {
        let expected = AwsStoragePrincipalEvidence::for_history(
            self.deployment_id,
            request,
            self.evidence.issued_at,
            self.evidence.expires_at,
        )?;
        self.verify_at(&expected, Utc::now().timestamp())
    }
}

#[async_trait::async_trait]
impl AwsStoragePrincipalChangeAuthorizer for AwsStoragePrincipalEvidenceVerifier {
    async fn authorize_change_on(
        &self,
        _transaction: &DatabaseTransaction,
        request: &AwsStoragePrincipalChange,
    ) -> Result<(), ModuleInstallationError> {
        let expected = AwsStoragePrincipalEvidence::for_change(
            self.deployment_id,
            request,
            self.evidence.issued_at,
            self.evidence.expires_at,
        )?;
        self.verify_at(&expected, Utc::now().timestamp())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AwsStoragePrincipalChangeAction, AwsStoragePrincipalHistoryEntry,
        AwsStoragePrincipalHistoryPurpose,
    };
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn principal_evidence_rejects_tampering_expiry_and_cross_deployment() {
        let key = SigningKey::from_bytes(&[42; 32]);
        let other_key = SigningKey::from_bytes(&[43; 32]);
        let deployment = Uuid::new_v4();
        let attestor = Uuid::new_v4();
        let raw = b"independently reviewed AWS inventory fixture";
        let mut request = AwsStoragePrincipalChange {
            evidence_id: Uuid::new_v4(),
            evidence_digest: crate::installation::sha256_digest(raw),
            attestor_id: attestor,
            account: "123456789012".into(),
            role_id: "AROAABCDEFGHIJKLMNOP".into(),
            purpose: AwsStoragePrincipalHistoryPurpose::GenerationIssuer,
            action: AwsStoragePrincipalChangeAction::Admit,
        };
        let now = Utc::now().timestamp();
        let evidence =
            AwsStoragePrincipalEvidence::for_change(deployment, &request, now - 1, now + 300)
                .unwrap();
        let signature = key.sign(&evidence.signing_bytes().unwrap()).to_bytes();
        let verifier = AwsStoragePrincipalEvidenceVerifier::new(
            deployment,
            attestor,
            key.verifying_key().to_bytes(),
            evidence.clone(),
            signature,
            raw,
        )
        .unwrap();
        assert!(verifier.verify_at(&evidence, now).is_ok());
        assert!(verifier.verify_at(&evidence, evidence.expires_at).is_err());
        assert!(
            verifier
                .verify_at(&evidence, evidence.issued_at - 1)
                .is_err()
        );
        request.action = AwsStoragePrincipalChangeAction::Revoke;
        let changed = AwsStoragePrincipalEvidence::for_change(
            deployment,
            &request,
            evidence.issued_at,
            evidence.expires_at,
        )
        .unwrap();
        assert!(verifier.verify_at(&changed, now).is_err());
        for (deployment_id, attestor_id, public_key, body) in [
            (
                Uuid::new_v4(),
                attestor,
                key.verifying_key().to_bytes(),
                raw.as_slice(),
            ),
            (
                deployment,
                Uuid::new_v4(),
                key.verifying_key().to_bytes(),
                raw.as_slice(),
            ),
            (
                deployment,
                attestor,
                other_key.verifying_key().to_bytes(),
                raw.as_slice(),
            ),
            (
                deployment,
                attestor,
                key.verifying_key().to_bytes(),
                b"altered".as_slice(),
            ),
        ] {
            assert!(
                AwsStoragePrincipalEvidenceVerifier::new(
                    deployment_id,
                    attestor_id,
                    public_key,
                    evidence.clone(),
                    signature,
                    body
                )
                .is_err()
            );
        }
        let mut overlong = evidence.clone();
        overlong.expires_at = overlong.issued_at + 901;
        assert!(overlong.signing_bytes().is_err());
    }

    #[tokio::test]
    async fn principal_evidence_authorizer_binds_exact_operation() {
        use sea_orm::{Database, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        let key = SigningKey::from_bytes(&[44; 32]);
        let deployment = Uuid::new_v4();
        let raw = b"review fixture";
        let request = AwsStoragePrincipalHistory {
            evidence_id: Uuid::new_v4(),
            attestor_id: Uuid::new_v4(),
            evidence_digest: crate::installation::sha256_digest(raw),
            entries: vec![AwsStoragePrincipalHistoryEntry {
                account: "123456789012".into(),
                role_id: "AROAABCDEFGHIJKLMNOP".into(),
                purpose: AwsStoragePrincipalHistoryPurpose::GenerationIssuer,
                dispatch_allowed: true,
            }],
        };
        let now = Utc::now().timestamp();
        let evidence =
            AwsStoragePrincipalEvidence::for_history(deployment, &request, now - 1, now + 300)
                .unwrap();
        let signature = key.sign(&evidence.signing_bytes().unwrap()).to_bytes();
        let verifier = AwsStoragePrincipalEvidenceVerifier::new(
            deployment,
            request.attestor_id,
            key.verifying_key().to_bytes(),
            evidence,
            signature,
            raw,
        )
        .unwrap();
        assert!(verifier.authorize_history_on(&tx, &request).await.is_ok());
        let change = AwsStoragePrincipalChange {
            evidence_id: request.evidence_id,
            attestor_id: request.attestor_id,
            evidence_digest: request.evidence_digest.clone(),
            account: request.entries[0].account.clone(),
            role_id: request.entries[0].role_id.clone(),
            purpose: request.entries[0].purpose,
            action: AwsStoragePrincipalChangeAction::Admit,
        };
        assert!(verifier.authorize_change_on(&tx, &change).await.is_err());
        let mut altered = request;
        altered.entries[0].dispatch_allowed = false;
        assert!(verifier.authorize_history_on(&tx, &altered).await.is_err());
        tx.rollback().await.unwrap();
    }

    #[test]
    fn principal_evidence_history_digest_is_order_independent_and_kind_bound() {
        let deployment = Uuid::new_v4();
        let mut request = AwsStoragePrincipalHistory {
            evidence_id: Uuid::new_v4(),
            attestor_id: Uuid::new_v4(),
            evidence_digest: crate::installation::sha256_digest(b"fixture"),
            entries: ["AROAABCDEFGHIJKLMNOP", "AROAQRSTUVWXYZABCDEF"]
                .into_iter()
                .map(|role_id| AwsStoragePrincipalHistoryEntry {
                    account: "123456789012".into(),
                    role_id: role_id.into(),
                    purpose: AwsStoragePrincipalHistoryPurpose::RestoreIssuer,
                    dispatch_allowed: true,
                })
                .collect(),
        };
        let a = AwsStoragePrincipalEvidence::for_history(deployment, &request, 100, 200).unwrap();
        request.entries.reverse();
        let b = AwsStoragePrincipalEvidence::for_history(deployment, &request, 100, 200).unwrap();
        assert_eq!(a.signing_bytes().unwrap(), b.signing_bytes().unwrap());
        request.entries[0].dispatch_allowed = false;
        let c = AwsStoragePrincipalEvidence::for_history(deployment, &request, 100, 200).unwrap();
        assert_ne!(a.request_digest, c.request_digest);
        let mut different_kind = a.clone();
        different_kind.kind = AwsStoragePrincipalEvidenceKind::Change;
        assert_ne!(
            a.signing_bytes().unwrap(),
            different_kind.signing_bytes().unwrap()
        );
    }
}
