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
fn channel_cache_generations_are_bounded_and_fail_safe() {
    let channel = source("apps/server/src/middleware/channel.rs");

    let versions = source("crates/modules/rustok-cache/embedded/src/tenant_local_versions.rs");
    for required in [
        "CHANNEL_CACHE_MAX_TENANT_VERSIONS",
        "versions: TenantCacheVersions",
        "TenantCacheVersions::new(max_tenant_versions)",
        "self.versions.token(tenant_id)",
        "self.versions.invalidate(tenant_id).clear_all",
        "self.versions.invalidate_all();",
        "self.cache.invalidate_all().await;",
        "before.filter(|_| channel_resolution_cache_usable(ctx))",
        "cache.tenant_version(tenant_id) != before",
        "version_exhaustion_disables_cache_instead_of_reusing_a_token",
        "tenant_version_registry_rotates_without_reusing_stale_tokens",
        "namespace_invalidation_rotates_default_and_tracked_tokens",
        "repeated_tenant_invalidation_does_not_grow_the_registry",
    ] {
        assert!(
            channel.contains(required),
            "channel cache generation contract must retain {required}"
        );
    }
    for required in [
        "struct TenantCacheVersionState",
        "next: u64",
        "default: u64",
        "tenants: HashMap<Uuid, u64>",
        "exhausted: bool",
        "self.next.checked_add(1)",
        "self.exhausted = true;",
        "state.tenants.len() >= self.max_tenants",
        "state.default = next;",
        "state.tenants.clear();",
    ] {
        assert!(
            versions.contains(required),
            "shared tenant fence must retain {required}"
        );
    }

    assert!(!channel.contains("wrapping_add"));
    assert!(!versions.contains("wrapping_add"));
    assert!(!channel.contains("tenant_versions: Arc<RwLock<HashMap<Uuid, u64>>>"));
    let full = channel
        .split_once("async fn invalidate_all(&self)")
        .expect("channel must expose full invalidation")
        .1;
    let fence = full.find("self.versions.invalidate_all();").unwrap();
    let clear = full.find("self.cache.invalidate_all().await;").unwrap();
    assert!(
        fence < clear,
        "rotate the namespace before physical eviction"
    );
}

#[test]
fn a_broken_invalidation_runtime_bypasses_the_resolution_cache() {
    // P2.4: a replica whose durable invalidation listener is not ready must not
    // serve a possibly-stale cached decision, and must not be reported as dead
    // either: it resolves against the owner on every request instead.
    let channel = source("apps/server/src/middleware/channel.rs");
    assert!(
        channel.contains("fn channel_resolution_cache_usable(ctx: &ServerRuntimeContext) -> bool")
    );
    assert!(channel.contains("Some(handle) => {"));
    assert!(channel.contains("let ready = handle.is_ready();"));
    assert!(channel.contains("channel_resolution_cache_bypassed"));
    assert!(
        channel.contains("None => !channel_invalidation_runtime_required(ctx),"),
        "only a host without durable runtime registration may use the local-only fence"
    );

    let guardrails = source("apps/server/src/services/runtime_guardrails.rs");
    let block = guardrails
        .find("channel resolution durable invalidation runtime")
        .expect("channel invalidation guardrail must stay registered");
    let severity = guardrails[block..]
        .find("RuntimeGuardrailStatus::")
        .expect("channel invalidation guardrail must declare a severity");
    assert_eq!(
        &guardrails[block + severity..block + severity + "RuntimeGuardrailStatus::Degraded".len()],
        "RuntimeGuardrailStatus::Degraded",
        "a stale routing cache degrades the replica, it does not take it out of rotation"
    );
}

#[test]
fn host_resolution_context_preserves_the_matched_target() {
    let channel = source("apps/server/src/middleware/channel.rs");
    assert!(
        channel.contains("fn from_decision(decision: ResolutionDecision, facts: &RequestFacts)")
    );
    assert!(channel.contains("ChannelResolutionSource::Host => facts"));
    assert!(channel.contains("ChannelTargetType::WebDomain.normalize_value(host)"));
    assert!(channel.contains("value == normalized_host"));
    assert!(
        channel.contains(".or_else(|| detail.targets.iter().find(|target| target.is_primary))")
    );
}

#[test]
fn channel_cache_is_registered_atomically() {
    let channel = source("apps/server/src/middleware/channel.rs");
    assert!(channel.contains("ctx.shared_insert_if_absent(candidate.clone())"));
    // Whitespace-normalized: the guarantee is the *sequence* "read the shared
    // cache, otherwise use the candidate", not the indentation rustfmt happens to
    // give it. The previous pin hard-coded eight leading spaces, so a re-indent
    // could have gutted the assertion without anyone noticing.
    let normalized = channel.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized
            .contains("ctx.shared_get::<Arc<ChannelResolutionCache>>() .unwrap_or(candidate)")
    );
    assert!(!channel.contains("ctx.shared_insert(cache.clone());"));
}

#[test]
fn native_and_rest_channel_mutations_publish_durable_invalidation() {
    let middleware_mod = source("apps/server/src/middleware/mod.rs");
    let wrapper = source("apps/server/src/middleware/channel_native_wrapper.rs");
    let adapter =
        source("crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs");
    let controller = source("apps/server/src/controllers/channel.rs");

    assert!(middleware_mod.contains("#[path = \"channel_native_wrapper.rs\"]\npub mod channel;"));
    assert!(wrapper.contains("response.status().is_success()"));
    assert!(wrapper.contains("invalidate_tenant_channel_cache_local(ctx, tenant_id).await;"));
    assert!(wrapper.contains("publish_channel_resolution_invalidation(ctx, tenant_id).await;"));
    assert!(wrapper.contains("base::invalidate_tenant_channel_cache(ctx, tenant_id).await;"));
    assert!(controller.contains("invalidate_tenant_channel_cache(ctx, tenant_id).await;"));

    let endpoint_marker = "endpoint = \"channel/";
    let mut native_paths = adapter
        .match_indices(endpoint_marker)
        .filter_map(|(start, _)| {
            let value = &adapter[start + "endpoint = \"".len()..];
            value.find('"').map(|end| &value[..end])
        })
        .filter(|endpoint| *endpoint != "channel/bootstrap")
        .map(|endpoint| format!("/api/fn/{endpoint}"))
        .collect::<Vec<_>>();

    assert!(
        !native_paths.is_empty(),
        "expected channel mutation endpoints"
    );
    native_paths.sort_unstable();

    let mut wrapper_paths = wrapper
        .split_once("const NATIVE_CHANNEL_MUTATION_PATHS: &[&str] = &[")
        .and_then(|(_, rest)| rest.split_once("];"))
        .map(|(body, _)| {
            body.lines()
                .filter_map(|line| {
                    let line = line.trim();
                    line.strip_prefix('"')
                        .and_then(|line| line.find('"').map(|end| line[..end].to_string()))
                })
                .collect::<Vec<_>>()
        })
        .expect("native channel wrapper must declare its mutation path list");

    assert!(
        wrapper_paths
            .iter()
            .all(|path| path.starts_with("/api/fn/channel/")),
        "native channel wrapper must contain only channel server-function paths"
    );
    wrapper_paths.sort_unstable();

    assert_eq!(
        wrapper_paths, native_paths,
        "native mutation path inventory must exactly match the channel admin server-function owner"
    );
    assert!(
        !wrapper_paths
            .iter()
            .any(|path| path == "/api/fn/channel/bootstrap")
    );
}

#[test]
fn durable_channel_generation_is_database_owned_and_supervised() {
    let migration = source(
        "crates/modules/rustok-channel/src/migrations/m20260716_000009_create_channel_resolution_invalidation_state.rs",
    );
    let migration_registry = source("crates/modules/rustok-channel/src/migrations/mod.rs");
    let runtime = source("apps/server/src/services/channel_cache_invalidation.rs");
    let bootstrap = source("apps/server/src/services/server_bootstrap.rs");
    let guardrails = source("apps/server/src/services/runtime_guardrails.rs");

    assert!(
        migration_registry
            .contains("m20260716_000009_create_channel_resolution_invalidation_state")
    );
    for table in [
        "channels",
        "channel_targets",
        "channel_module_bindings",
        "channel_oauth_apps",
        "channel_resolution_policy_sets",
        "channel_resolution_policy_rules",
    ] {
        assert!(
            migration.contains(&format!("\"{table}\"")),
            "durable generation must cover {table}"
        );
    }
    for required in [
        "generation = generation + 1",
        "AFTER INSERT OR UPDATE OR DELETE",
        "AFTER {event_sql} ON {table}",
        "read_resolution_invalidation_generation",
        "CHANNEL_RESOLUTION_RECONCILE_INTERVAL",
        "subscribe_local_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL)",
        "consume_subscription_with_recovery",
        "self.invalidator.invalidate_all().await;",
        "spawn_supervised_worker",
        "struct ChannelCacheInvalidationHealth",
        "self.health.mark_failed()",
        ".mark_ready(observed_at, observed_epoch, generation)",
        "CHANNEL_RESOLUTION_GENERATION_READ_TIMEOUT",
        "CHANNEL_RESOLUTION_VERIFICATION_MAX_AGE",
        "readiness_expires_without_a_new_durable_observation",
        "in_flight_observation_cannot_undo_a_later_worker_failure",
        "reconciliation_timeout_degrades_until_a_new_read_succeeds",
        "pending_generation_floor",
        "failed_notification_floor_survives_periodic_recovery_and_lower_messages",
        "supervised_setup_panic_marks_the_cache_unready_before_restart",
    ] {
        assert!(
            migration.contains(required) || runtime.contains(required),
            "durable channel invalidation contract must retain {required}"
        );
    }
    assert!(!runtime.contains("SELECT id FROM tenants"));
    assert!(bootstrap.contains("start_channel_cache_invalidation_listener"));
    assert!(guardrails.contains("ChannelCacheInvalidationListenerHandle"));
    assert!(guardrails.contains("channel resolution durable invalidation runtime"));
    assert!(guardrails.contains(".map(|handle| handle.is_ready())"));
}

#[test]
fn cache_workflow_retains_channel_compiled_evidence() {
    let workflow = source(".github/workflows/cache-hardening.yml");
    for required in [
        "crates/modules/rustok-channel/**",
        "apps/server/src/services/channel_cache_invalidation*.rs",
        "apps/server/tests/channel_cache*.rs",
        "cargo check -p rustok-channel --lib",
        "cargo test -p rustok-channel invalidation_generation --lib",
        "cargo test -p rustok-server channel_cache_invalidation --lib",
        "cargo test -p rustok-server --test channel_cache_resolved_value",
        "cargo clippy -p flex --lib -- -D warnings",
        "cargo clippy -p rustok-channel --lib -- -D warnings",
        "postgres-channel:",
        "RUSTOK_CHANNEL_TEST_POSTGRES_URL",
        "cargo test -p rustok-channel --test postgres_invalidation_generation -- --ignored --nocapture --test-threads=1",
        "RUSTOK_CACHE_REDIS_SERVER_BIN: /usr/bin/redis-server",
        "sudo apt-get install -y redis-server redis-tools",
        "cargo test -p rustok-server redis_publication_drives_remote_replica_readiness_recovery --lib -- --ignored --nocapture --test-threads=1",
        "cargo test -p rustok-server --test channel_cache_resolved_value -- --ignored --nocapture --test-threads=1",
    ] {
        assert!(
            workflow.contains(required),
            "cache workflow must retain compiled evidence command: {required}"
        );
    }

    let generation = source("crates/modules/rustok-channel/src/invalidation_generation.rs");
    for required in [
        "durable_generation_converges_across_replica_readers_without_pubsub",
        "missing_generation_state_fails_closed_and_recovers_after_restore",
    ] {
        assert!(
            generation.contains(required),
            "channel generation tests must retain {required}"
        );
    }

    let runtime = source("apps/server/src/services/channel_cache_invalidation_runtime_tests.rs");
    for required in [
        "independent_replicas_fail_closed_and_recover_without_redis",
        "local_listener_lag_fails_closed_and_recovers_from_durable_state",
        "redis_publication_drives_remote_replica_readiness_recovery",
        "for _ in 0..300",
        "RecvError::Lagged",
        "assert_eq!(outcome.local_subscribers, 2);",
        "tokio::time::timeout(Duration::from_secs(3)",
        "let ctx_c = ServerRuntimeContext::new",
        "assert!(!recovering_remote.is_ready());",
        "publish_redis_until_readiness(&cache_a, &recovering_remote, true, 2).await;",
    ] {
        assert!(
            runtime.contains(required),
            "channel replica recovery evidence must retain {required}"
        );
    }
    assert!(runtime.contains("wait_for_readiness(&handle_a, false).await;"));
    assert!(runtime.contains("wait_for_readiness(&handle_b, true).await;"));

    let services_mod = source("apps/server/src/services/mod.rs");
    assert!(services_mod.contains("mod channel_cache_invalidation_resolved_value_tests;"));
    let lag_resolved =
        source("apps/server/src/services/channel_cache_invalidation_resolved_value_tests.rs");
    for required in [
        "local_listener_lag_recovers_readiness_and_remote_resolved_value",
        "channel_middleware::resolve",
        "Some(\"Before listener lag\")",
        "for _ in 0..300",
        "assert_eq!(outcome.local_subscribers, 2);",
        "assert!(!outcome.redis_published);",
        "RecvError::Lagged",
        "wait_for_readiness(&handle, false).await;",
        "No replacement fast-path publication is sent.",
        "restore_generation_state(&db, generation).await;",
        "wait_for_channel_name(&app, &tenant_context, \"After listener lag\").await;",
        "wait_for_readiness(&handle, true).await;",
    ] {
        assert!(
            lag_resolved.contains(required),
            "combined channel lag/value evidence must retain {required}"
        );
    }
    assert!(!lag_resolved.contains("publish_channel_resolution_invalidation"));

    let resolved = source("apps/server/tests/channel_cache_resolved_value.rs");
    for required in [
        "missed_publication_refreshes_remote_resolved_value_via_durable_poll",
        "database_state_loss_fails_closed_and_recovers_resolved_value",
        "generation_regression_rebuilds_remote_resolved_value",
        "redis_invalidation_refreshes_remote_resolved_channel_value_before_poll",
        "redis_restart_reconnects_existing_replicas_and_refreshes_value_before_poll",
        "channel_middleware::resolve",
        "Before invalidation",
        "After database recovery",
        "After generation regression",
        "During Redis outage",
        "After Redis reconnect",
        "No publication occurs.",
        "PUBSUB",
        "NUMSUB",
        "tokio::time::timeout(Duration::from_secs(7)",
        "tokio::time::timeout(Duration::from_secs(3)",
        "publish_channel_resolution_invalidation(&ctx_a, tenant.id).await;",
    ] {
        assert!(
            resolved.contains(required),
            "resolved channel value evidence must retain {required}"
        );
    }

    let postgres =
        source("crates/modules/rustok-channel/tests/postgres_invalidation_generation.rs");
    for required in [
        "postgres_generation_is_transactional_concurrent_and_recoverable",
        "ConnectOptions::new(url.to_string())",
        "let replica = connect_postgres(url.as_str()).await;",
        "let mutation_a = tokio::spawn",
        "let mutation_b = tokio::spawn",
        "migration.up(&manager).await.unwrap();",
    ] {
        assert!(
            postgres.contains(required),
            "PostgreSQL channel generation evidence must retain {required}"
        );
    }
}
