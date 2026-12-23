use uuid::Uuid;

/// This deployed Product Relation namespace deliberately retains its original digest framing
pub const RELATION_CALLER_IDEMPOTENCY_NAMESPACE: &str = "commerce-graphql-relation";

/// Derives the owner receipt identity for a caller-supplied Relation command key.
pub fn scoped_caller_idempotency_key(
    tenant_id: Uuid,
    user_id: Uuid,
    operation: &str,
    subject_id: Option<Uuid>,
    caller_key: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(tenant_id.as_bytes());
    digest.update(user_id.as_bytes());
    digest.update(operation.as_bytes());
    if let Some(subject_id) = subject_id {
        digest.update(subject_id.as_bytes());
    }
    digest.update(caller_key.trim().as_bytes());
    format!(
        "{RELATION_CALLER_IDEMPOTENCY_NAMESPACE}:{operation}:{}",
        hex::encode(digest.finalize())
    )
}
