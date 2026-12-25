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
    let mut content = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    if let Some(parent) = path.parent() {
        for line in content.clone().lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("include!(\"")
                && let Some(inc_file) = rest.strip_suffix("\");")
            {
                let inc_path = parent.join(inc_file);
                if inc_path.exists()
                    && let Ok(inc_content) = std::fs::read_to_string(&inc_path)
                {
                    content.push('\n');
                    content.push_str(&inc_content);
                }
            } else if let Some(rest) = trimmed.strip_prefix("#[path = \"")
                && let Some(mod_file) = rest.strip_suffix("\"]")
            {
                let mod_path = parent.join(mod_file);
                if mod_path.exists()
                    && let Ok(mod_content) = std::fs::read_to_string(&mod_path)
                {
                    content.push('\n');
                    content.push_str(&mod_content);
                }
            }
        }
    }
    content
}

#[test]
fn variable_payload_caches_use_weighted_capacity() {
    let weighted_caches = [
        "apps/server/src/services/field_definition_cache_base.rs",
        "apps/server/src/services/rbac_runtime.rs",
        "apps/server/src/middleware/channel.rs",
        "apps/server/src/services/marketplace_catalog_cache_base.rs",
    ];

    for relative in weighted_caches {
        let source = source(relative);
        assert!(
            source.contains("LocalCache::weighted"),
            "variable-size host cache must use the Cache-owned weighted factory: {relative}"
        );
    }
    for middleware in ["tenant", "locale"] {
        let host = source(&format!("apps/server/src/middleware/{middleware}.rs"));
        assert!(host.contains(".snapshot_cache("));
        assert!(!host.contains("LocalCache::"));
    }
    let owner = source("crates/modules/rustok-cache/src/local.rs");
    assert!(owner.contains("values: LocalCache::weighted("));
    assert!(owner.contains(".weigher(move |key, value| weigher(key, value).max(1))"));
    assert!(owner.contains(".max_capacity(local_capacity(max_weight_bytes))"));
    let redirects = source("crates/modules/rustok-seo/src/services/redirects.rs");
    assert!(redirects.contains("models: LocalCache::weighted("));
    assert!(redirects.contains("lookups: LocalCache::weighted("));
    assert!(redirects.contains("redirect_cache_entry_weight(&key.0, entry)"));
    assert!(redirects.contains("redirect_lookup_cache_entry_weight(&key.0, lookup)"));
}

#[test]
fn database_backed_hot_misses_are_coalesced() {
    for relative in [
        "apps/server/src/middleware/tenant.rs",
        "apps/server/src/middleware/locale.rs",
        "apps/server/src/middleware/channel.rs",
        "crates/modules/rustok-seo/src/services/redirects.rs",
    ] {
        let source = source(relative);
        assert!(
            source.contains(".try_get_with("),
            "database-backed cache miss must be coalesced: {relative}"
        );
    }
}

#[test]
fn channel_cache_bounds_request_keys_and_negative_results() {
    let channel = source("apps/server/src/middleware/channel.rs");
    assert!(
        channel.contains("bounded_cache_component"),
        "request-controlled channel selectors must not be stored verbatim in cache keys"
    );
    assert!(
        channel.contains("Sha256::digest"),
        "channel selector cache components must remain cryptographically bounded"
    );
    assert!(
        channel.contains("CHANNEL_NEGATIVE_CACHE_TTL"),
        "missing channel resolutions must keep an independent short negative TTL"
    );
    assert!(
        channel.contains("LocalCache::weighted_with_value_ttl(")
            && channel.contains("Self::ttl_for")
            && channel.contains("CachedChannelResolution::Found(_) => CHANNEL_CACHE_TTL")
            && channel.contains("CachedChannelResolution::Missing => CHANNEL_NEGATIVE_CACHE_TTL"),
        "positive and negative channel resolutions must retain separate expirations"
    );
}

#[test]
fn redis_rate_limit_operations_are_bounded_and_redacted() {
    let rate_limit = source("crates/modules/rustok-cache/src/fixed_window_counter.rs");
    let admission = source("crates/modules/rustok-cache/src/admission_counter.rs");
    assert!(
        rate_limit.contains("RATE_LIMIT_REDIS_OPERATION_TIMEOUT"),
        "Redis rate-limit connection, Lua and health operations must retain a deadline"
    );
    assert!(
        rate_limit.contains("redis_with_timeout("),
        "Redis rate-limit operations must use the shared timeout wrapper"
    );
    assert!(
        rate_limit.contains("redis_rate_limit_key"),
        "Redis rate-limit identities must use a bounded canonical key helper"
    );
    assert!(
        rate_limit.contains("Sha256::digest(identity.as_bytes())"),
        "Redis rate-limit keys must not contain raw IP, tenant or OAuth identity"
    );
    for required in [
        ".clamp(MIN_FIXED_WINDOW, MAX_FIXED_WINDOW)",
        "window.as_millis().clamp(1, i64::MAX as u128) as i64",
        "fixed_window_millis(self.window)",
    ] {
        assert!(
            admission.contains(required),
            "Cache counter window must retain the bounded owner contract: {required}"
        );
    }
    for required in [
        ".arg(window_ms)",
        "redis.call('SET', KEYS[1], '1', 'PX', ARGV[1], 'NX')",
        "redis.call('PEXPIRE', KEYS[1], ARGV[1])",
        "decode_redis_rate_limit_result(current, ttl, window_ms)",
    ] {
        assert!(
            rate_limit.contains(required),
            "Redis rate-limit TTL must stay bounded and validated in milliseconds: {required}"
        );
    }
}

#[test]
fn weighted_backend_uses_cache_service_owned_redis_client() {
    let weighted = source("crates/modules/rustok-cache/src/weighted.rs");
    assert!(
        weighted
            .contains("self.shared_value_backend(prefix, ttl, max_weight_bytes, true, options)")
            && source("crates/modules/rustok-cache/src/shared_backend.rs")
                .contains("SharedClientRedisCacheBackend::new"),
        "weighted backend must reuse the CacheService-owned Redis client"
    );
    assert!(
        !weighted.contains("redis_url()"),
        "weighted backend must not reopen Redis from a URL"
    );
    assert!(
        !weighted.contains("RedisCacheBackend::with_circuit_breaker"),
        "weighted backend must not use the legacy URL constructor"
    );
}

#[test]
fn default_backend_factory_uses_the_service_owned_redis_client() {
    let service = source("crates/modules/rustok-cache/src/service.rs");

    assert!(
        service.contains("self.backend_shared_client(prefix, ttl, max_capacity)"),
        "the default backend factory must delegate to the service-owned client path"
    );
    assert!(
        service.contains(
            "self.backend_shared_client_with_options(prefix, ttl, max_capacity, options)"
        ),
        "the per-call backend factory must delegate to the service-owned client path"
    );
    assert!(
        !service.contains("async fn raw_backend("),
        "the default factory must not retain a second URL-based Redis construction path"
    );
    assert!(
        !service.contains("RedisCacheBackend::with_circuit_breaker"),
        "the default factory must not reopen Redis from the stored URL"
    );
}

#[test]
fn generic_invalidation_and_loader_inputs_are_bounded() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let policy = source("crates/modules/rustok-cache/src/policy.rs");

    for required in [
        "MAX_CACHE_INVALIDATION_CHANNEL_BYTES",
        "MAX_CACHE_INVALIDATION_KEY_BYTES",
        "MAX_CACHE_LOAD_KEY_BYTES",
        "DEFAULT_MAX_IN_FLIGHT_CACHE_LOADS",
        "ChannelTooLong",
        "KeyTooLong",
        "cache load coordinator saturated",
    ] {
        assert!(
            service.contains(required),
            "generic cache resource contract must retain {required}"
        );
    }
    assert!(
        service.contains("load_or_fill_rejects_empty_and_oversized_keys_before_loader"),
        "load-key bounds must retain regression coverage"
    );
    assert!(
        service.contains("unique_in_flight_loads_are_bounded_without_breaking_same_key_coalescing"),
        "unique-flight capacity must retain regression coverage"
    );
    assert!(
        policy.contains("zero_ttl_policy_is_rejected_before_cache_or_loader_work"),
        "load policies must not report a successful fill when zero TTL deletes the value"
    );
}

#[test]
fn shared_fallback_health_does_not_mask_primary_degradation() {
    let fallback = source("crates/modules/rustok-cache/src/fallback.rs");
    let weighted = source("crates/modules/rustok-cache/src/weighted.rs");
    let shared = source("crates/modules/rustok-cache/src/shared_backend.rs");

    assert!(
        fallback.contains("self.primary.health().await"),
        "fallback health must report the shared primary state"
    );
    assert!(
        weighted.contains("self.shared_value_backend(")
            && !weighted.contains("DegradationAwareFallbackBackend::new"),
        "weighted Redis backends must use degradation-aware fallback"
    );
    assert!(
        shared.contains("DegradationAwareFallbackBackend::new"),
        "entry-count shared Redis backends must use degradation-aware fallback"
    );
}

#[test]
fn stale_refresh_is_bounded_deduplicated_and_atomic() {
    let cache_port = source("crates/modules/rustok-cache/ports/src/lib.rs");
    let core_atomic = source("crates/libs/rustok-core/src/cache_atomic.rs");
    let refresh = source("crates/modules/rustok-cache/src/refresh.rs");
    let observability = source("crates/modules/rustok-cache/src/observability.rs");
    let shared = source("crates/modules/rustok-cache/src/shared_backend.rs");
    let fallback = source("crates/modules/rustok-cache/src/fallback.rs");
    let weighted = source("crates/modules/rustok-cache/src/weighted.rs");
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let atomic_cas = source("crates/modules/rustok-cache/tests/atomic_cas.rs");

    for required in [
        "MAX_CACHE_REFRESH_KEY_BYTES",
        "CacheRefreshSchedule::InvalidKey",
        "validate_refresh_request(&key, expected_schema_version, max_encoded_bytes)?",
        "coordinator_rejects_invalid_keys_without_running_refresh",
        "swr_rejects_invalid_key_before_backend_or_loader_work",
        "invalid_swr_configuration_does_not_delete_a_valid_entry",
        "CacheRefreshTaskCompletionGuard",
        "dropping_unpolled_refresh_future_releases_lease_and_counts_failure",
        "system_clock_rejects_refresh_that_expires_while_loader_runs",
    ] {
        assert!(
            refresh.contains(required),
            "stale refresh resource contract must retain {required}"
        );
    }
    assert!(
        observability.contains("rustok_cache_refresh_rejected_total"),
        "rejected stale refresh work must remain observable without key labels"
    );
    assert!(
        cache_port.contains("pub enum CacheCompareAndSetOutcome"),
        "the backend contract must expose explicit CAS applied/mismatch outcomes"
    );
    assert!(
        cache_port.contains("atomic cache compare-and-set is not supported by this backend"),
        "unsupported CAS backends must fail closed instead of emulating GET plus SET"
    );
    assert!(
        core_atomic.contains("IN_MEMORY_WRITE_LOCK_STRIPES"),
        "in-memory CAS and ordinary writes must share bounded striped locks"
    );
    assert!(
        core_atomic.contains(".and_compute_with(move |current|"),
        "local CAS must couple comparison and mutation in one Moka entry operation"
    );
    assert!(
        shared.contains("SHARED_REDIS_COMPARE_AND_SET_SCRIPT")
            && shared.contains("current ~= ARGV[1]")
            && shared.contains("PSETEX"),
        "service-owned Redis CAS must use one binary-safe conditional Lua operation"
    );
    for (name, source) in [
        ("fallback", fallback.as_str()),
        ("weighted", weighted.as_str()),
        ("service instrumentation", service.as_str()),
        ("shared instrumentation", shared.as_str()),
    ] {
        assert!(
            source.contains("compare_and_set"),
            "{name} must delegate the atomic CAS contract"
        );
    }
    assert!(
        fallback.contains("compare_and_set_fails_closed_when_shared_primary_is_unavailable"),
        "distributed fallback CAS must retain fail-closed outage coverage"
    );
    assert!(
        refresh.contains(
            ".compare_and_set_at_epoch(observed_epoch, &key, &observed_bytes, bytes, ttl)"
        ),
        "background refresh must publish through backend-level atomic CAS"
    );
    assert!(
        !refresh.contains("backend.get(&key).await?.as_deref() != Some(observed_bytes.as_slice())"),
        "background refresh must not use a racy prewrite GET check"
    );
    assert!(
        refresh.contains("concurrent_replacement_wins_over_slow_stale_refresh"),
        "SWR must retain regression coverage for superseded refresh writes"
    );
    assert!(
        atomic_cas.contains("real_redis_compare_and_set_is_binary_safe_and_conditionally_deletes"),
        "atomic Redis CAS must retain live integration coverage"
    );
}

#[test]
fn invalidation_recovery_is_two_phase_and_monotonic() {
    let invalidation = source("crates/modules/rustok-cache/src/invalidation.rs");
    let bounded = source("crates/modules/rustok-cache/src/bounded_invalidation.rs");
    assert!(
        invalidation.contains("UnverifiedFirst"),
        "unseeded invalidation consumers must not trust the first observed generation"
    );
    assert!(
        bounded.contains("pub fn acknowledge_recovery("),
        "gap recovery must be acknowledged only after clear/rebuild succeeds"
    );
    assert!(
        invalidation.contains("OffsetRegressed"),
        "durable invalidation offsets must never move backwards"
    );
    assert!(
        invalidation.contains("gap_does_not_advance_until_recovery_is_acknowledged"),
        "gap tracking must retain regression coverage for failed recovery"
    );
}

#[test]
fn generation_fallback_is_trusted_monotonic_and_bounded() {
    let generation = source("crates/modules/rustok-cache/src/generation.rs");
    let backend_generation = source("crates/modules/rustok-cache/src/backend_generation.rs");
    assert!(
        generation.contains("NoLocalSnapshot"),
        "Redis generation failure without a trusted local snapshot must fail closed"
    );
    assert!(
        generation.contains("GenerationRegressed"),
        "shared generation loss must not lower a locally observed generation"
    );
    assert!(
        generation.contains("DEFAULT_MAX_LOCAL_GENERATION_SNAPSHOTS"),
        "trusted generation snapshots must have a default process memory bound"
    );
    assert!(
        generation.contains("LocalSnapshotCapacityExceeded"),
        "new generation namespaces must fail closed after snapshot capacity is reached"
    );
    assert!(
        generation
            .contains("trusted_local_snapshots_are_bounded_without_evicting_existing_namespaces"),
        "generation capacity must retain regression coverage without evicting trusted state"
    );
    for required in [
        "MAX_GENERATION_OPERATION_ATTEMPTS",
        "snapshot_is_current",
        "get_discards_old_namespace_result_when_generation_changes_midflight",
        "set_never_replays_old_value_into_new_generation",
    ] {
        assert!(
            backend_generation.contains(required),
            "generation-aware cache operations must retain {required}"
        );
    }
}

#[test]
fn typed_loading_invalidates_raced_incompatible_values() {
    let typed = source("crates/modules/rustok-cache/src/typed.rs");
    assert!(
        typed.contains("incompatible_value_racing_after_initial_probe_is_invalidated"),
        "typed loading must retain race regression coverage"
    );
    assert!(
        typed.contains("backend.invalidate(&key).await?"),
        "typed validation failures must propagate shared invalidation failures"
    );
}

#[test]
fn distributed_lease_deadline_is_usable_after_confirmation() {
    let lease = source("crates/modules/rustok-cache/src/lease.rs");
    assert!(
        lease.contains("OperationTimeoutNotLessThanTtl"),
        "lease operation timeout must remain strictly below lease TTL"
    );
    assert!(
        lease.contains("ExpiredBeforeConfirmation"),
        "a lease confirmed after its deadline must not be returned as acquired"
    );
    assert!(
        lease.contains("MAX_LEASE_CACHE_KEY_BYTES"),
        "lease source keys must be bounded before hashing"
    );
}

#[test]
fn cache_values_and_keys_have_bounded_versioned_contracts() {
    let key = source("crates/modules/rustok-cache/src/key.rs");
    let envelope = source("crates/modules/rustok-cache/src/envelope.rs");

    for required in [
        "MAX_CACHE_KEY_BYTES",
        "MAX_CACHE_IDENTITY_BYTES",
        "MAX_CACHE_KEY_INPUT_BYTES",
        "MAX_CACHE_KEY_DYNAMIC_COMPONENTS",
        "IdentityTooLong",
        "TooManyDynamicComponents",
    ] {
        assert!(
            key.contains(required),
            "canonical cache key contract must retain {required}"
        );
    }
    assert!(
        envelope.contains("DEFAULT_MAX_CACHE_ENVELOPE_BYTES"),
        "typed cache envelopes must retain an explicit maximum encoded size"
    );
    assert!(
        envelope.contains("CACHE_ENVELOPE_FORMAT_VERSION"),
        "typed cache envelopes must remain wire-format versioned"
    );
    assert!(
        envelope.contains("ser_flavors::Size::default()"),
        "cache envelopes must be measured before output allocation"
    );
    assert!(
        envelope.contains("BoundedEnvelopeWriter"),
        "cache envelope output must remain physically bounded during serialization"
    );
    assert!(
        !envelope.contains("postcard::to_stdvec(self)"),
        "cache envelope limits must not be checked only after allocating the complete output"
    );
}

#[test]
fn cache_contracts_have_single_owners() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let shared = source("crates/modules/rustok-cache/src/shared_backend.rs");
    let weighted = source("crates/modules/rustok-cache/src/weighted.rs");
    let instrumentation = source("crates/modules/rustok-cache/src/instrumentation.rs");
    let invalidation = source("crates/modules/rustok-cache/src/invalidation.rs");
    let generation = source("crates/modules/rustok-cache/src/generation.rs");

    // One instrumentation wrapper: the factories alias it instead of re-implementing counters.
    assert!(
        instrumentation.contains("pub(crate) struct InstrumentedCacheBackend"),
        "the cache instrumentation wrapper must have exactly one implementation"
    );
    for (name, source_text) in [
        ("service", service.as_str()),
        ("shared_backend", shared.as_str()),
        ("weighted", weighted.as_str()),
    ] {
        assert!(
            !source_text.contains("struct Instrumented"),
            "{name} must not reintroduce a second instrumentation wrapper"
        );
        assert!(
            source_text.contains("crate::instrumentation::InstrumentedCacheBackend"),
            "{name} must reuse the shared instrumentation wrapper"
        );
    }
    assert!(
        instrumentation.contains("hits: self.hits.load(Ordering::Relaxed),"),
        "observed hits must not add inner counters, which double counted every hit"
    );

    // The transport owns its byte limits; there is no second gap tracker.
    assert!(
        invalidation.contains("CacheInvalidationMessage::try_new"),
        "payload construction must be validated by the transport constructor"
    );
    assert!(
        !invalidation.contains("pub struct CacheInvalidationGapTracker"),
        "the unbounded gap tracker must stay deleted; BoundedCacheInvalidationGapTracker is canonical"
    );

    // A lost shared generation is healed, not just reported.
    assert!(
        generation.contains("GENERATION_CATCH_UP_SCRIPT"),
        "shared generation loss must be repaired with an advance-only script"
    );
    assert!(
        generation.contains("SharedBumpAppliedLocalLag"),
        "a bump after a successful INCR must be distinguishable from a failed bump"
    );
}

#[test]
fn cache_publish_reports_shared_transport_failures() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let durable = source("crates/modules/rustok-cache/src/durable_invalidation_service.rs");

    assert!(
        service.contains("pub async fn publish(")
            && service.contains("Result<CacheInvalidationOutcome, CacheInvalidationError>"),
        "cache invalidation publication must return a Result"
    );
    assert!(
        service.contains("CacheInvalidationError::SharedTransport"),
        "a configured-but-failing Redis publish must be reported, not swallowed"
    );
    assert!(
        durable.contains("DurableCacheInvalidationError::Transport"),
        "durable publication must propagate the shared transport failure"
    );
}

#[test]
fn cache_admin_authority_has_one_rule_for_both_transports() {
    let system = source("apps/server/src/graphql/system.rs");
    let transport = source("crates/modules/rustok-cache/admin/src/transport.rs");
    let api = source("crates/libs/rustok-api/src/context/host_authority.rs");
    let host = source("apps/server/src/host_authority.rs");

    // One owner for the rule itself.
    assert!(
        api.contains("pub fn authorizes_host_or_permission("),
        "the cache admin authority rule must be owned by the shared host contract"
    );
    // ... and one owner for the request scope that the rule reads.
    assert!(
        host.contains("pub use rustok_api::{current_host_authority, with_host_authority_scope};")
            && !host.contains("task_local!"),
        "the host must not define a second host-authority task-local scope"
    );

    // GraphQL cache diagnostics accept a tenant settings administrator, not only a host operator.
    assert!(
        system.contains("fn require_cache_read_authority(")
            && system.contains("rustok_api::authorizes_host_or_permission("),
        "cacheHealth must evaluate the shared authority rule"
    );
    let cache_health = system
        .split("async fn cache_health(")
        .nth(1)
        .expect("cache_health resolver must exist");
    assert!(
        !cache_health
            .lines()
            .take(6)
            .any(|line| line.contains("require_host_read()")),
        "cacheHealth must not be limited to host-global authority while the admin UI uses it"
    );

    // The native transport evaluates the same rule with the same required authority per operation.
    let normalized = transport.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains(
            "rustok_api::authorizes_host_or_permission(Some(auth), required, host_authority)"
        ),
        "the native cache admin transport must reuse the shared authority rule"
    );
    assert!(
        !transport.contains("fn ensure_cache_admin_permission("),
        "the native transport must not keep a second, hardcoded permission check"
    );
    for (required, level, operation) in [
        (
            "SETTINGS_READ",
            "Read",
            "cache health and cache settings reads",
        ),
        ("SETTINGS_MANAGE", "Manage", "cache settings writes"),
    ] {
        let expected = format!(
            "native_scope( &rustok_api::Permission::{required}, \
             rustok_api::HostAuthority::{level}, )"
        );
        assert!(
            normalized.contains(&expected),
            "{operation} must require the {level} level"
        );
    }
}

#[test]
fn cache_readiness_has_one_predicate_for_every_consumer() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let redis_status = source("crates/modules/rustok-cache/src/redis_status.rs");
    let health = source("apps/server/src/controllers/health.rs");

    // Both readiness surfaces must consult recovery, not just connectivity.
    assert!(
        redis_status.contains("&& self.generation_recovery_pending == 0"),
        "RedisCacheStatus::is_healthy must require completed recovery"
    );
    let report = service
        .split("impl CacheHealthReport {")
        .nth(1)
        .expect("CacheHealthReport must expose its readiness views");
    assert!(
        report.contains("pub fn is_connected(") && report.contains("pub fn is_healthy("),
        "CacheHealthReport must keep the transport and readiness views separate"
    );
    assert!(
        report.contains("self.redis_recovery_pending == 0")
            && report.contains("self.redis_recovery_error.is_none()"),
        "CacheHealthReport::is_healthy must require completed recovery, like RedisCacheStatus"
    );

    // The host readiness probe must not collapse the two causes into one message.
    assert!(
        health.contains("report.is_connected()") && health.contains("cache recovery is incomplete"),
        "readiness must report incomplete recovery instead of a transport outage"
    );
}

#[test]
fn cache_ttl_policy_cannot_be_built_without_its_constructor() {
    let policy = source("crates/modules/rustok-cache/src/policy.rs");

    // An exposed enum let a caller build `Fixed(Duration::ZERO)`, which every backend reads as a
    // deletion. The policy must stay opaque so the constructors are the only entry point.
    assert!(
        policy.contains("pub struct CacheTtlPolicy"),
        "CacheTtlPolicy must stay an opaque struct"
    );
    assert!(
        !policy.contains("pub enum CacheTtlPolicy"),
        "an exposed CacheTtlPolicy enum re-opens zero-TTL construction"
    );
    assert!(
        policy.contains("enum CacheTtlPolicyKind"),
        "the private representation must be named CacheTtlPolicyKind"
    );
    let kind = policy
        .split("enum CacheTtlPolicyKind {")
        .nth(1)
        .expect("private policy representation must exist");
    assert!(
        !kind
            .split("}\n")
            .next()
            .unwrap_or_default()
            .contains("pub "),
        "the policy representation must not expose its variants"
    );

    // Both TTL constructors own the zero-TTL rule.
    for constructor in ["pub fn fixed(", "pub fn deterministic_jitter("] {
        let body = policy
            .split(constructor)
            .nth(1)
            .unwrap_or_else(|| panic!("{constructor} must exist"));
        assert!(
            body.split("pub fn ")
                .next()
                .unwrap_or_default()
                .contains("CachePolicyError::ZeroTtl"),
            "{constructor} must reject a zero TTL"
        );
    }
}

#[test]
fn every_cache_backend_wrapper_forwards_state_reconciliation() {
    // The fail-closed fallback state can only be lifted through `reconcile_local_state`; a wrapper
    // that forgets to forward it leaves every caller behind that wrapper permanently suspended.
    for (file, wrapper) in [
        (
            "crates/modules/rustok-cache/src/backend_lifecycle.rs",
            "ManagedValueBackend",
        ),
        (
            "crates/modules/rustok-cache/src/backend_generation.rs",
            "GenerationAwareCacheBackend",
        ),
        (
            "crates/modules/rustok-cache/src/backend_generation_recovery.rs",
            "GenerationRecoveryHealthBackend",
        ),
        (
            "crates/modules/rustok-cache/src/cas_observability.rs",
            "ObservedCacheBackend",
        ),
        (
            "crates/modules/rustok-cache/src/fallback.rs",
            "DegradationAwareFallbackBackend",
        ),
        (
            "crates/modules/rustok-cache/src/instrumentation.rs",
            "InstrumentedCacheBackend",
        ),
    ] {
        let text = source(file);
        let impl_block = text
            .split(&format!("impl CacheBackend for {wrapper} {{"))
            .nth(1)
            .unwrap_or_else(|| panic!("{wrapper} must implement CacheBackend"));
        let body = impl_block.split("\n}\n").next().unwrap_or(impl_block);
        assert!(
            body.contains("reconcile_local_state"),
            "{wrapper} must forward reconcile_local_state instead of ignoring the recovery contract"
        );
    }
}

#[test]
fn cache_generation_fences_are_forwarded_by_outer_wrappers() {
    for file in [
        "crates/modules/rustok-cache/src/backend_lifecycle.rs",
        "crates/modules/rustok-cache/src/instrumentation.rs",
        "crates/modules/rustok-cache/src/backend_generation_recovery.rs",
        "crates/modules/rustok-cache/src/cas_observability.rs",
    ] {
        let text = source(file);
        for method in ["write_epoch", "set_at_epoch", "compare_and_set_at_epoch"] {
            assert!(
                text.contains(&format!("fn {method}(")),
                "{file} must forward {method}"
            );
        }
    }
}

#[test]
fn shared_value_backend_retirement_is_runtime_owned() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let runtime = source("apps/server/src/services/cache_runtime.rs");
    let lifecycle = source("apps/server/src/services/app_lifecycle.rs");
    assert!(service.contains("ManagedValueBackend::new("));
    assert!(service.contains("in_flight_construction_cannot_publish_after_retirement"));
    assert!(service.contains("source_load_cannot_publish_after_value_backend_retirement"));
    assert!(runtime.contains("cache.retire_value_backends()"));
    let drain = lifecycle.find("event_forwarder_drain.await;").unwrap();
    let retire = lifecycle.find("cache.retire_value_backends();").unwrap();
    assert!(
        drain < retire,
        "value backend retirement must follow event drain"
    );
    let wait = lifecycle
        .find("cache.wait_for_retired_value_backends()")
        .unwrap();
    assert!(
        retire < wait,
        "value backend drain must follow terminal admission closure"
    );
    assert!(lifecycle.contains("failures.record(\"Cache value backend drain\")"));
    assert!(service.contains("recreated_handle_rejects_epoch_from_previous_activation"));
}

#[test]
fn memory_activation_uses_the_single_factory_and_keeps_cross_target_switch_closed() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let shared = source("crates/modules/rustok-cache/src/shared_backend.rs");
    let lifecycle = source("crates/modules/rustok-cache/src/backend_lifecycle.rs");
    assert!(service.contains("only explicit memory-to-memory cache activation is supported"));
    let compact = service
        .split_whitespace()
        .collect::<String>()
        .replace(",)", ")");
    assert!(compact.contains(
        "candidate.matches(&registry.admission,registry.admission.activation_revision())"
    ));
    assert!(service.contains("barrier.publish_activation(revision)"));
    assert!(lifecycle.contains("fn activation_revision(&self) -> u64"));
    assert!(service.contains("self.build_shared_value_backend(&key).await"));
    assert!(shared.contains("self.build_shared_value_backend(&key).await"));
    assert!(lifecycle.contains("replace_quiesced_target("));
    assert!(lifecycle.contains("self.admission.admit_waiting().await?"));
}

#[test]
fn generation_and_invalidation_share_the_resolved_target() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let generation = source("crates/modules/rustok-cache/src/generation.rs");
    assert!(service.contains("CacheInvalidationService::new(Arc::clone(&target))"));
    assert!(
        generation
            .contains("CacheNamespaceGenerationStore::new(Arc::clone(self.resolved_target()))")
    );
    assert!(!generation.contains("store.redis_required ="));
}

#[test]
fn durable_subscribers_require_successful_recovery_before_delivery() {
    let generation = source("crates/modules/rustok-cache/src/backend_generation.rs");
    assert!(generation.contains(".read_verified_shared(prefix)"));
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let strict = service
        .split("pub async fn consume_subscription_with_recovery<")
        .nth(1)
        .unwrap()
        .split("/// Publish one validated invalidation")
        .next()
        .unwrap();
    let subscribe = strict
        .find("open_redis_invalidation_subscription(client, channel)")
        .unwrap();
    let recovery = strict.find("recover().await?").unwrap();
    let delivery = strict.find("handler(message).await").unwrap();
    assert!(subscribe < recovery && recovery < delivery);
    for owner in [
        "tenant_cache_generation",
        "tenant_locale_generation",
        "channel_cache_invalidation",
        "rbac_cache_invalidation",
    ] {
        let owner_source = source(&format!("apps/server/src/services/{owner}.rs"));
        assert!(owner_source.contains(".consume_subscription_with_recovery("));
        if owner.starts_with("tenant_") {
            assert!(
                owner_source.contains(
                    ".read_authoritative_backend_generation(TENANT_CACHE_BACKEND_PREFIX)"
                )
            );
        }
    }
}

#[test]
fn candidate_transport_reuses_wire_contract_without_serving_publication() {
    let service = source("crates/modules/rustok-cache/src/service.rs");
    let target = source("crates/modules/rustok-cache/src/backend_target.rs");
    let host = source("apps/server/src/services/cache_runtime.rs");
    assert!(host.contains("CacheService::from_mode("));
    assert!(!host.contains("CACHE_CANDIDATE_INVALIDATION_CHANNELS"));
    for (owner, channel) in [
        (
            "channel_cache_invalidation",
            "CHANNEL_RESOLUTION_INVALIDATION_CHANNEL",
        ),
        (
            "rbac_cache_invalidation",
            "RBAC_PERMISSION_INVALIDATION_CHANNEL",
        ),
        ("tenant_cache_generation", "TENANT_CACHE_GENERATION_CHANNEL"),
        (
            "tenant_locale_generation",
            "TENANT_CACHE_GENERATION_CHANNEL",
        ),
    ] {
        assert!(!host.contains(channel));
        let owner_source = source(&format!("apps/server/src/services/{owner}.rs"));
        let declaration = owner_source
            .find(&format!(".declare_candidate_channel({channel})"))
            .unwrap();
        let local = owner_source[declaration..]
            .find(".subscribe_local_channel(")
            .unwrap();
        assert!(local > 0);
    }
    let preparation = service
        .split("pub async fn prepare_value_backend_target(")
        .nth(1)
        .unwrap()
        .split("pub async fn activate_memory_value_backend_target(")
        .next()
        .unwrap();
    let snapshot = preparation.find("candidate_channel_snapshot()?").unwrap();
    let probe_start = preparation.find("PreparedCacheTarget::prepare(").unwrap();
    let fence = preparation
        .find("ensure_candidate_channel_snapshot(&channels)?")
        .unwrap();
    assert!(snapshot < probe_start && probe_start < fence);
    assert!(target.contains("verify_candidate_invalidation_transport("));
    assert!(service.contains("open_redis_invalidation_subscription(client, channel).await?"));
    assert!(service.contains("publish_redis_invalidation_message(&mut manager, message).await"));
    let probe = service
        .split("pub(crate) async fn verify_candidate_invalidation_transport(")
        .nth(1)
        .unwrap()
        .split("/// Failure of the cache invalidation fan-out.")
        .next()
        .unwrap();
    assert!(probe.contains("rustok-cache:activation-probe:"));
    assert!(probe.contains("drop(subscription)"));
    assert!(!probe.contains("self.local"));
    assert!(!probe.contains("tokio::spawn"));
}

#[test]
fn candidate_preparation_is_isolated_from_serving_generation() {
    let target = source("crates/modules/rustok-cache/src/backend_target.rs");
    let service = source("crates/modules/rustok-cache/src/service.rs");
    assert!(target.contains("SharedClientRedisCacheBackend::new("));
    assert!(target.contains("verify_value_operations("));
    assert!(target.contains("candidate_generation_scopes(prefixes)"));
    assert!(target.contains("read_candidate_generation(&client, &scope.prefix)"));
    assert!(target.contains("owner_recovery_required_prefixes"));
    assert!(service.contains("prefixes.dedup()"));
    let generation = source("crates/modules/rustok-cache/src/generation.rs");
    let candidate_read = generation
        .split("pub(crate) async fn read_candidate_generation(")
        .nth(1)
        .unwrap()
        .split("fn parse_candidate_generation(")
        .next()
        .unwrap();
    assert!(candidate_read.contains("generation_key(namespace)"));
    assert!(!candidate_read.contains("catch_up_shared("));
    assert!(!candidate_read.contains("observe_shared("));
    assert!(!target.contains("DegradationAwareFallbackBackend::new("));
    assert!(!target.contains("CacheService::from_"));
    assert!(!target.contains("wrap_generation_aware_backend("));
    assert!(service.contains("candidate_preparation_does_not_replace_serving_state"));
    assert!(service.contains("unreachable_redis_candidate_does_not_fall_back_to_memory"));
}
