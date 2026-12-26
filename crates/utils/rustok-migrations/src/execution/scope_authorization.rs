//! Independently signed, bounded permission to start isolated Standard scope
//! recovery steps. A reviewed archive request is not itself this authority.

use super::{ExecutionError, RestoredPhasePreview, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use uuid::Uuid;

pub const STANDARD_SCOPE_EXECUTION_CONTRACT: &str = "rustok.backup.standard_scope_execution.v1";
const MAX_LIFETIME_SECONDS: i64 = 3600;
const MAX_DOCUMENT_BYTES: u64 = 64 * 1024;

/// The independently configured recovery authority attests current operator,
/// verified source compatibility and target release/schema evidence for
/// this exact request. The digests are references, not self-verifying data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeExecutionPayload {
    pub contract: String,
    pub operation_id: Uuid,
    pub actor_id: Uuid,
    pub policy_revision: String,
    pub request_sha256: String,
    pub target_release_receipt_digest: String,
    pub source_compatibility_evidence_digest: String,
    pub target_schema_evidence_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeExecutionAuthorization {
    pub payload: StandardScopeExecutionPayload,
    pub signature: String,
}

/// Not deserializable or constructible by an archive caller.
pub(crate) struct VerifiedStandardScopeAuthorization {
    pub(super) expires_at: DateTime<Utc>,
    pub(super) operation_id: Uuid,
    pub(super) actor_id: Uuid,
    pub(super) signed_authorization_sha256: String,
    pub(super) target_release_receipt_digest: String,
}

fn denied(reason: &'static str) -> ExecutionError {
    ExecutionError::InvalidRestoredHistory(reason)
}

pub(super) fn canonical_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

impl StandardScopeExecutionAuthorization {
    pub fn read(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        reader
            .take(MAX_DOCUMENT_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
            return Err(denied("scope execution authorization is too large"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub(crate) fn verify(
        &self,
        preview: &RestoredPhasePreview,
        trusted_key_base64: &str,
    ) -> Result<VerifiedStandardScopeAuthorization> {
        let verified = self.verify_historical_signature(preview, trusted_key_base64)?;
        if verified.expires_at <= Utc::now() {
            return Err(denied("scope execution authorization expired"));
        }
        Ok(verified)
    }

    // Historical signature verification never grants permission to execute.
    // Expiry does not invalidate an earlier signature, but no inference
    // about when the migrations ran or current policy is made here.
    pub(super) fn verify_historical_signature(
        &self,
        preview: &RestoredPhasePreview,
        trusted_key_base64: &str,
    ) -> Result<VerifiedStandardScopeAuthorization> {
        let payload = &self.payload;
        let now = Utc::now();
        if payload.contract != STANDARD_SCOPE_EXECUTION_CONTRACT
            || payload.operation_id.is_nil()
            || payload.actor_id.is_nil()
            || payload.policy_revision.is_empty()
            || payload.policy_revision.len() > 128
            || payload.policy_revision.trim() != payload.policy_revision
            || payload.policy_revision.chars().any(char::is_control)
            || payload.request_sha256 != preview.acknowledgement_sha256
            || payload.issued_at > now
            || payload.expires_at <= payload.issued_at
            || payload.expires_at - payload.issued_at
                > chrono::Duration::seconds(MAX_LIFETIME_SECONDS)
            || !canonical_digest(&payload.target_release_receipt_digest)
            || !canonical_digest(&payload.source_compatibility_evidence_digest)
            || !canonical_digest(&payload.target_schema_evidence_digest)
            || !canonical_digest(&payload.signer_key_digest)
        {
            return Err(denied(
                "scope execution authorization identity, evidence or validity differs",
            ));
        }
        verify_scope_signature(
            payload,
            &self.signature,
            trusted_key_base64,
            &payload.signer_key_digest,
        )?;
        Ok(VerifiedStandardScopeAuthorization {
            expires_at: payload.expires_at,
            operation_id: payload.operation_id,
            actor_id: payload.actor_id,
            signed_authorization_sha256: rustok_api::manifest_hash::hash_manifest(self)?,
            target_release_receipt_digest: payload.target_release_receipt_digest.clone(),
        })
    }
}

pub(super) fn verify_scope_signature<T: serde::Serialize>(
    payload: &T,
    signature_base64: &str,
    trusted_key_base64: &str,
    signer_key_digest: &str,
) -> Result<()> {
    if trusted_key_base64.len() != 44 || signature_base64.len() != 88 {
        return Err(denied("invalid recovery signer key or signature"));
    }
    let key: [u8; 32] = STANDARD
        .decode(trusted_key_base64)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| denied("invalid recovery signer key"))?;
    if signer_key_digest != format!("sha256:{}", hex::encode(Sha256::digest(key))) {
        return Err(denied("recovery signer key is not trusted"));
    }
    let signature: [u8; 64] = STANDARD
        .decode(signature_base64)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| denied("invalid recovery signature"))?;
    let verifying_key =
        VerifyingKey::from_bytes(&key).map_err(|_| denied("invalid recovery signer key"))?;
    let bytes = rustok_api::manifest_hash::canonical_json_bytes(payload)?;
    verifying_key
        .verify_strict(&bytes, &Signature::from_bytes(&signature))
        .map_err(|_| denied("recovery signature was rejected"))?;
    Ok(())
}
