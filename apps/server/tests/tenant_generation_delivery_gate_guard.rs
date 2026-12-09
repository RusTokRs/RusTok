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

fn assert_ordered(source: &str, markers: &[&str]) {
    let mut remaining = source;
    for marker in markers {
        let (_, after) = remaining
            .split_once(marker)
            .unwrap_or_else(|| panic!("missing delivery marker in order: {marker}"));
        remaining = after;
    }
}

#[test]
fn every_runtime_transport_uses_the_canonical_listener_gate() {
    let factory = source("apps/server/src/services/event_transport_factory.rs");
    let gate = source("apps/server/src/services/tenant_generation_delivery_gate.rs");
    let middleware = source("apps/server/src/middleware/mod.rs");

    let (initializer, effects) = factory
        .split_once("\nfn with_delivery_effects(")
        .expect("shared delivery effect chain");
    let (effects, _) = effects
        .split_once("\n#[cfg(test)]")
        .expect("the delivery chain must live in production code");
    assert_ordered(
        effects,
        &[
            "let projected = Arc::new(ArtifactEventProjectionTransport::new(projector, downstream))",
            "let gate = TenantGenerationDeliveryGate::with_runtime_link(projected, runtime, cache.clone())",
            "TenantCacheGenerationTransport::new(",
            "Arc::new(gate),",
            "cache.clone(),",
        ],
    );

    let (_, routes) = initializer
        .split_once("let runtime = match delivery_profile")
        .expect("explicit runtime profile selection");
    let (journal, outbox_profiles) = routes
        .split_once("EventDeliveryProfile::Outbox | EventDeliveryProfile::OutboxIggy => {")
        .expect("separate journal from SQL outbox profiles");
    let (_, relay_selection) = outbox_profiles
        .split_once(
            "let (relay, iggy_mode) = if delivery_profile == EventDeliveryProfile::Outbox {",
        )
        .expect("explicit local and broker branches");
    let (local, broker) = relay_selection
        .split_once("let iggy_transport = open_configured_iggy")
        .expect("broker connection is not part of local SQL delivery");
    let (broker, _) = broker
        .split_once("let relay_config = RelayRuntimeConfig::new")
        .expect("shared registration happens after route composition");
    assert_ordered(
        journal,
        &[
            "rustok_events_module::journal_module_delivery(",
            "move |downstream| {",
            "let downstream = with_delivery_effects(",
            "downstream,",
            "EventDeliveryProfile::Iggy,",
        ],
    );
    assert_ordered(
        local,
        &[
            "let target = with_delivery_effects(",
            "LocalEventDeliveryTransport::new(listener_bus.clone())",
            "EventDeliveryProfile::Outbox,",
            "rustok_events_module::local_outbox_relay(ctx.db(), target)",
        ],
    );
    assert_ordered(
        broker,
        &[
            "rustok_events_module::legacy_iggy_relay(",
            "move |downstream| {",
            "with_delivery_effects(",
            "downstream,",
            "EventDeliveryProfile::OutboxIggy,",
        ],
    );

    for required in [
        "tenant_cache_generation_listener_snapshot(ctx).await",
        "TenantCacheGenerationListenerStatus::Healthy",
        "snapshot.local_ready",
        "unrelated_cache_subscriber_cannot_satisfy_the_tenant_listener_gate",
        "canonical_local_listener_allows_downstream_delivery",
    ] {
        assert!(
            gate.contains(required),
            "delivery gate must retain {required}"
        );
    }
    assert_ordered(
        &gate,
        &[
            "invalidate_effective_policy_cache_for_event(",
            "self.ensure_listener_ready(&ctx).await?",
            "self.inner.publish(envelope).await",
        ],
    );
    assert!(!gate.contains("local_subscribers"));

    assert!(middleware.contains("tenant_invalidation_listener_snapshot(ctx).await"));
    assert!(middleware.contains("TenantInvalidationListenerStatus::Healthy"));
    assert!(middleware.contains("listener.local_ready"));
    assert!(!middleware.contains("outcome.local_subscribers"));
}
