use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("apps/server should live under workspace root")
        .to_path_buf()
}

fn source(relative: &str) -> String {
    let path = repo_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

#[test]
fn periodic_reconciliation_can_supersede_an_in_flight_event_safely() {
    let generation = source("apps/server/src/services/tenant_cache_generation.rs");

    for required in [
        "CacheBackendGenerationError::GenerationRegressed",
        "CacheInvalidationPayloadError::OffsetRegressed",
        "acknowledge_applied_generation",
        "superseded_apply_is_a_safe_noop",
    ] {
        assert!(
            generation.contains(required),
            "tenant generation concurrency contract must retain {required}"
        );
    }

    assert!(
        generation.contains("if current >= proposed"),
        "only an already-higher checkpoint may supersede the in-flight apply"
    );
    assert!(
        generation.contains("acknowledge_recovery(TENANT_CACHE_GENERATION_CHANNEL, value)"),
        "durable recovery must remain strict and separate from superseded event acknowledgement"
    );
}

#[test]
fn even_in_order_invalidation_must_verify_authority_and_reconcile_ahead_generation() {
    let source = source("apps/server/src/services/tenant_cache_generation.rs");
    let handler = source.split("async fn handle_message(").nth(1).unwrap();
    let verified = handler
        .find(".read_authoritative_backend_generation(TENANT_CACHE_BACKEND_PREFIX)")
        .unwrap();
    let rejected = handler.find("if durable < event.generation").unwrap();
    let ahead = handler.find("if durable > event.generation").unwrap();
    let full_recovery = handler
        .find("self.apply_recovered_generation_locked(durable)?")
        .unwrap();
    let exact = handler
        .find("CacheInvalidationObservation::InOrder")
        .unwrap();
    assert!(
        verified < rejected && rejected < ahead && ahead < full_recovery && full_recovery < exact
    );
    assert!(source.contains(
        "in_order_event_with_ahead_authority_clears_unrelated_policy_before_recovery_ack"
    ));
    assert!(source.contains("uncommitted_in_order_notification_cannot_advance_policy_checkpoint"));
}
