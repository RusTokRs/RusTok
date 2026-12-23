use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Stable namespace for caller keys accepted by every Product Bundle ingress.
///
/// Kept compatible with the initial Commerce GraphQL namespace so existing retries retain their
/// receipt identity as native and GraphQL adapters converge on this owner helper.
pub const BUNDLE_CALLER_IDEMPOTENCY_NAMESPACE: &str = "commerce-graphql-bundle";

/// Derives the owner receipt identity for a caller-supplied Bundle command key.
///
/// This deployed Product Bundle namespace deliberately retains its original digest framing:
/// receipt keys are durable, so switching the formula would orphan in-flight and replayable
/// Commerce GraphQL receipts after an upgrade. A transition to a newly framed key must support
/// both receipt identities atomically rather than silently replacing this formula. Callers must
/// validate the caller key (non-empty, bounded length) before calling this.
pub fn scoped_caller_idempotency_key(
    tenant_id: Uuid,
    user_id: Uuid,
    operation: &str,
    subject_id: Option<Uuid>,
    caller_key: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(tenant_id.as_bytes());
    digest.update(user_id.as_bytes());
    digest.update(operation.as_bytes());
    if let Some(subject_id) = subject_id {
        digest.update(subject_id.as_bytes());
    }
    digest.update(caller_key.trim().as_bytes());
    format!(
        "{BUNDLE_CALLER_IDEMPOTENCY_NAMESPACE}:{operation}:{}",
        hex::encode(digest.finalize())
    )
}

