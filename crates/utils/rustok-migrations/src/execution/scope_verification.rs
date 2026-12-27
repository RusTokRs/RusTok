//! Independent current attestation of a reviewed isolated recovery packet.
//! A trusted signature binds the packet, not a traffic or migration grant.

use super::{
    ExecutionError, RestoredOwnerCoverageBundle, RestoredOwnerCoverageReview, RestoredPhasePreview,
    Result, StandardScopeCompletionReceipt, StandardScopeExecutionAuthorization,
    StandardScopeSchemaEvidence, review_owner_reference_coverage,
    scope_authorization::{canonical_digest, verify_scope_signature},
    verify_standard_scope_schema,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
use uuid::Uuid;

pub const STANDARD_SCOPE_VERIFICATION_CONTRACT: &str =
    "rustok.backup.standard_scope_verification.v1";

/// Independently reviewed current coverage/placement assertions. The
/// evidence digests reference the verifier's own records, not proof that
/// the signer actually consulted the relevant authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeVerificationPayload {
    pub contract: String,
    pub operation_id: Uuid,
    pub reviewer_id: Uuid,
    pub policy_revision: String,
    pub reviewed_request_sha256: String,
    pub signed_execution_authorization_sha256: String,
    pub completion_sha256: String,
    pub target_release_receipt_digest: String,
    pub schema_evidence_digest: String,
    pub coverage_bundle_sha256: String,
    pub owner_roster_evidence_digest: String,
    pub endpoint_mount_evidence_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeVerificationAttestation {
    pub payload: StandardScopeVerificationPayload,
    pub signature: String,
}

#[derive(Debug, Serialize)]
pub struct StandardScopeVerifiedRecovery {
    pub operation_id: Uuid,
    pub reviewer_id: Uuid,
    pub policy_revision: String,
    pub attestation_sha256: String,
    pub coverage_bundle_sha256: String,
    pub reported_coverage: RestoredOwnerCoverageReview,
    pub journal_and_schema_match: bool,
    pub owner_observations_attested: bool,
    pub issuer_revocation_verified: bool,
    pub serving_authorized: bool,
}

/// Actual reviewed inputs and independently configured trust anchors.
pub struct StandardScopeVerificationContext<'a> {
    pub preview: &'a RestoredPhasePreview,
    pub acknowledgement: &'a str,
    pub execution: &'a StandardScopeExecutionAuthorization,
    pub execution_key: &'a str,
    pub completion: &'a StandardScopeCompletionReceipt,
    pub schema: &'a StandardScopeSchemaEvidence,
    pub pg_dump: &'a Path,
    pub coverage: &'a RestoredOwnerCoverageBundle,
    pub attestation: &'a StandardScopeVerificationAttestation,
    pub verification_key: &'a str,
    pub verification_policy_revision: &'a str,
}

fn invalid(reason: &'static str) -> ExecutionError {
    ExecutionError::InvalidRestoredHistory(reason)
}

impl StandardScopeVerificationAttestation {
    pub fn read(reader: impl Read) -> Result<Self> {
        const MAX_BYTES: u64 = 64 * 1024;
        let mut bytes = Vec::new();
        reader.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("scope verification attestation exceeds size bound"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn verify_current(&self, context: &StandardScopeVerificationContext<'_>) -> Result<()> {
        let StandardScopeVerificationContext {
            preview,
            execution,
            completion,
            schema,
            coverage,
            verification_key: trusted_key,
            verification_policy_revision: trusted_policy_revision,
            ..
        } = *context;
        let payload = &self.payload;
        let now = Utc::now();
        if payload.contract != STANDARD_SCOPE_VERIFICATION_CONTRACT
            || payload.operation_id.is_nil()
            || payload.reviewer_id.is_nil()
            || payload.operation_id != execution.payload.operation_id
            || payload.operation_id != completion.payload.operation_id
            || payload.policy_revision.is_empty()
            || payload.policy_revision.len() > 128
            || payload.policy_revision.trim() != payload.policy_revision
            || payload.policy_revision.chars().any(char::is_control)
            || payload.policy_revision != trusted_policy_revision
            || payload.reviewed_request_sha256 != preview.acknowledgement_sha256
            || payload.reviewed_request_sha256 != completion.payload.reviewed_request_sha256
            || payload.signed_execution_authorization_sha256
                != rustok_api::manifest_hash::hash_manifest(execution)?
            || payload.signed_execution_authorization_sha256
                != completion.payload.signed_authorization_sha256
            || payload.completion_sha256 != completion.receipt_sha256
            || payload.target_release_receipt_digest
                != execution.payload.target_release_receipt_digest
            || payload.target_release_receipt_digest
                != completion.payload.target_release_receipt_digest
            || payload.schema_evidence_digest != schema.digest()?
            || payload.schema_evidence_digest != execution.payload.target_schema_evidence_digest
            || payload.coverage_bundle_sha256 != rustok_api::manifest_hash::hash_manifest(coverage)?
            || !canonical_digest(&payload.owner_roster_evidence_digest)
            || !canonical_digest(&payload.endpoint_mount_evidence_digest)
            || !canonical_digest(&payload.signer_key_digest)
            || payload.signer_key_digest == execution.payload.signer_key_digest
            || payload.issued_at < execution.payload.issued_at
            || payload.issued_at > now
            || payload.expires_at <= now
            || payload.expires_at <= payload.issued_at
            || payload.expires_at - payload.issued_at > chrono::Duration::hours(1)
        {
            return Err(invalid(
                "independent verification attestation differs from reviewed evidence or current policy",
            ));
        }
        verify_scope_signature(
            payload,
            &self.signature,
            trusted_key,
            &payload.signer_key_digest,
        )
    }
}

/// Check independent signed coverage before connecting, then observe the
/// exact live schema and journal under the normal recovery fence. Recheck
/// attestation freshness after the read. No DDL, role changes, traffic or
/// worker admission is performed; authenticated inputs do not prove issuer
/// revocation status or that the supplied roster is actually exhaustive.
pub async fn verify_attested_standard_scope_recovery(
    url: &str,
    inventory: crate::MigrationInventory,
    context: StandardScopeVerificationContext<'_>,
) -> Result<StandardScopeVerifiedRecovery> {
    let StandardScopeVerificationContext {
        preview,
        acknowledgement,
        execution,
        execution_key,
        completion,
        schema,
        pg_dump,
        coverage,
        attestation,
        ..
    } = context;
    let reported_coverage = review_owner_reference_coverage(completion, coverage)?;
    attestation.verify_current(&context)?;
    verify_standard_scope_schema(
        url,
        inventory,
        preview,
        acknowledgement,
        execution,
        execution_key,
        completion,
        schema,
        pg_dump,
    )
    .await?;
    attestation.verify_current(&context)?;
    Ok(StandardScopeVerifiedRecovery {
        operation_id: attestation.payload.operation_id,
        reviewer_id: attestation.payload.reviewer_id,
        policy_revision: attestation.payload.policy_revision.clone(),
        attestation_sha256: rustok_api::manifest_hash::hash_manifest(attestation)?,
        coverage_bundle_sha256: attestation.payload.coverage_bundle_sha256.clone(),
        reported_coverage,
        journal_and_schema_match: true,
        owner_observations_attested: true,
        issuer_revocation_verified: false,
        serving_authorized: false,
    })
}
