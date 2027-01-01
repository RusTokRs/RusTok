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

    let owner = source("crates/modules/rustok-events-module/src/runtime_preparation.rs");
    let (sql, journal) = owner
        .split_once("async fn prepare_journal(")
        .expect("Journal and SQL drain must be separate owner paths");
    assert!(initializer.contains("rustok_events_module::prepare_event_graph("));
    assert!(
        initializer.contains("|requirements| prepare_delivery_effects(ctx, &cache, requirements)")
    );
    assert!(!initializer.contains("match delivery_profile"));
    assert_ordered(
        initializer,
        &[
            "fn prepare_delivery_effects(",
            "with_delivery_effects(",
            "downstream,",
            "historical_local_drain,",
        ],
    );
    assert_ordered(
        journal,
        &[
            "prepare_effects(DeliveryEffectContext {",
            "independent_consumer_intake: true,",
            "crate::journal_module_delivery(",
            "move |downstream| decorate(downstream)",
        ],
    );
    assert_ordered(
        sql,
        &[
            "prepare_effects(DeliveryEffectContext {",
            "historical_local_drain: legacy,",
            "historical_factory.historical_route(",
            "decorate.clone(),",
            "selected.validate(&identity, &request.relay_admission.policy)?;",
            "let target =",
            "LocalEventDeliveryTransport::new(",
            "listener_bus.clone(),",
            ".local_relay(request.db, target, &request.relay_admission.policy)",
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
