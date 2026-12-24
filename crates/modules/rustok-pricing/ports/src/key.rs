use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Versioned, length-framed caller identity. All ingress adapters share it.
pub fn scoped_caller_idempotency_key(
    tenant: Uuid,
    actor: Uuid,
    operation: &str,
    subject: Option<Uuid>,
    caller_key: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(b"pricing-command-v1");
    digest.update(tenant.as_bytes());
    digest.update(actor.as_bytes());
    digest.update((operation.len() as u64).to_be_bytes());
    digest.update(operation.as_bytes());
    match subject {
        Some(id) => {
            digest.update([1]);
            digest.update(id.as_bytes());
        }
        None => digest.update([0]),
    }
    let key = caller_key.trim();
    digest.update((key.len() as u64).to_be_bytes());
    digest.update(key.as_bytes());
    format!("pricing-command-v1:{}", hex::encode(digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caller_identity_is_stable_and_scoped() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let subject = Uuid::new_v4();
        let key = scoped_caller_idempotency_key(tenant, actor, "upsert", Some(subject), "key");
        assert_eq!(
            key,
            scoped_caller_idempotency_key(tenant, actor, "upsert", Some(subject), " key ")
        );
        assert_ne!(
            key,
            scoped_caller_idempotency_key(tenant, actor, "discount", Some(subject), "key")
        );
        assert_ne!(
            key,
            scoped_caller_idempotency_key(tenant, actor, "upsert", None, "key")
        );
        assert_ne!(
            key,
            scoped_caller_idempotency_key(tenant, Uuid::new_v4(), "upsert", Some(subject), "key")
        );
    }
}
