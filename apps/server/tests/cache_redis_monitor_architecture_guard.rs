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
fn monitor_probes_immediately_and_refreshes_on_a_bounded_interval() {
    let host = source("apps/server/src/services/cache_redis_status_monitor.rs");
    let monitor = source("crates/modules/rustok-cache/src/backend_status_monitor.rs");
    assert!(
        monitor.contains("const CACHE_REDIS_STATUS_INTERVAL: Duration = Duration::from_secs(10)")
    );
    assert!(host.contains(
        "await_worker_startup_or_stop(&stop, cache.prepare_backend_status_monitor()).await"
    ));
    assert!(host.contains("prepared.start(stop.subscribe())"));
    assert!(monitor.contains("let initial = self.redis_status().await"));
    assert!(!host.contains(".redis_status()"));
    assert!(!host.contains(".redis_configuration_present()"));
    assert!(monitor.contains("tokio::time::interval(CACHE_REDIS_STATUS_INTERVAL)"));
    assert!(monitor.contains("let current = cache.redis_status().await"));
}

#[test]
fn monitor_starts_after_required_cache_listeners_before_events_publication() {
    let factory = source("apps/server/src/services/event_transport_factory.rs");
    let tenant = factory
        .find("start_tenant_cache_generation_listener(ctx, cache.clone())")
        .expect("tenant generation listener must start");
    let rbac = factory
        .find("start_rbac_cache_invalidation_listener(ctx, cache.clone())")
        .expect("RBAC cache invalidation listener must start");
    let monitor = factory
        .find("start_cache_status_monitor(")
        .expect("Redis status monitor must start during cache runtime bootstrap");
    let publish = factory
        .find("if !publish_event_runtime(")
        .expect("Events runtime must be published");
    assert!(tenant < rbac && rbac < monitor && monitor < publish);
}

#[test]
fn monitor_logs_only_bounded_state_not_error_text_or_urls() {
    let monitor = source("crates/modules/rustok-cache/src/backend_status_monitor.rs");
    assert!(monitor.contains("redis_url_present = current.url_present"));
    assert!(monitor.contains("redis_client_initialized = current.client_initialized"));
    assert!(monitor.contains("redis_connectivity_healthy = current.connectivity_healthy"));
    assert!(!monitor.contains("last_error ="));
    assert!(!monitor.contains("redis_url()"));
}

#[test]
fn monitor_is_owned_supervised_and_restartable() {
    let host = source("apps/server/src/services/cache_redis_status_monitor.rs");
    let monitor = source("crates/modules/rustok-cache/src/backend_status_monitor.rs");
    for required in [
        "CacheStatusMonitorRuntime",
        "task: std::sync::Mutex<Option<JoinHandle<()>>>",
        "task.abort();",
        "CacheStatusMonitorStartLock",
        "shared_insert_if_absent(CacheStatusMonitorStartLock::default())",
        "await_worker_startup_or_stop(&stop, start_lock.0.lock()).await",
        "existing.is_running()",
        "existing.abort();",
        "monitor_handle_reports_terminal_tasks",
        "shared_insert(CacheStatusMonitorHandle::new(task))",
        "join_retiring_listener_tasks",
        "take_tasks_for_shutdown",
    ] {
        assert!(host.contains(required), "Host must retain {required}");
    }
    for required in [
        "supervise_cache_redis_status_worker",
        "std::panic::catch_unwind(AssertUnwindSafe(&mut worker_factory))",
        "AssertUnwindSafe(worker).catch_unwind()",
        "factory_panicked",
        "worker_panicked",
        "worker_exited",
        "monitor_supervisor_restarts_after_worker_panic",
        "monitor_supervisor_restarts_after_factory_panic",
        "memory_backend_prepares_metrics_without_spawning_a_worker",
        "required_backend_still_has_a_supervised_monitor_without_a_client",
    ] {
        assert!(
            monitor.contains(required),
            "Redis status monitor must retain {required}"
        );
    }
    assert!(!host.contains("pub struct CacheStatusMonitorHandle;"));
    assert!(!host.contains("supervise_cache_redis_status_worker"));
}
