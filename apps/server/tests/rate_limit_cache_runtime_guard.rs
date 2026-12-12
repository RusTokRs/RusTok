#[test]
fn rate_limit_cleanup_worker_does_not_own_the_cache_forever() {
    let wrapper = include_str!("../src/middleware/rate_limit.rs");
    let base = include_str!("../src/middleware/rate_limit_base.rs");
    let bootstrap = include_str!("../src/services/app_runtime.rs");

    assert!(wrapper.contains("#[path = \"rate_limit_base.rs\"]"));
    assert!(wrapper.contains("fn cleanup_task_has_external_owners"));
    assert!(wrapper.contains("Arc::strong_count(limiter) > 1"));
    assert!(wrapper.contains("if !cleanup_task_has_external_owners(&limiter)"));
    assert!(wrapper.contains("return;"));
    assert!(wrapper.contains("limiter.cleanup_expired().await"));

    assert!(base.contains("pub struct RateLimiter"));
    // Fixed-window counters are admission authority, not an eviction cache.
    assert!(base.contains("MemoryRateLimitState::new("));
    assert!(base.contains("MEMORY_BACKEND_MAX_ENTRIES"));
    assert!(base.contains("self.requests.len() >= self.max_entries"));
    assert!(base.contains("self.deadlines.push_back((now + window, key))"));
    assert!(base.contains("state.expire(Instant::now())"));
    assert!(!base.contains(".time_to_idle("));
    assert!(base.contains("pub async fn cleanup_expired(&self)"));

    assert!(bootstrap.contains("cleanup_task(limiter_for_cleanup).await"));
    assert!(!bootstrap.contains("rate_limit_base::cleanup_task"));
}

#[test]
fn distributed_limiter_is_constructed_through_the_cache_owner() {
    let base = include_str!("../src/middleware/rate_limit_base.rs");
    let tests = include_str!("../src/middleware/rate_limit_tests.rs");
    assert!(base.contains(".redis_fixed_window_counter("));
    for source in [base, tests] {
        assert!(!source.contains("redis::Client"));
        assert!(!source.contains("RedisFixedWindowCounter::from_client("));
    }
}
